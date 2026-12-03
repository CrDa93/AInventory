use anyhow::{Result, bail};
use serde::Serialize;
use sqlx::{FromRow, PgPool};

#[derive(Debug, Serialize, FromRow)]
pub struct Product {
    pub sku: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub price_cents: i64,
    pub stock: i32,
}

#[derive(Debug, Serialize, FromRow)]
pub struct OrderLine {
    pub sku: String,
    pub name: String,
    pub quantity: i32,
    pub unit_price_cents: i64,
}

#[derive(Debug, Serialize, FromRow)]
pub struct Order {
    pub id: i64,
    pub customer_name: String,
    pub status: String,
    pub created_at: String,
    pub total_cents: i64,
    #[sqlx(skip)]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<OrderLine>,
}

// macros, not consts, so concat! yields &'static str, which sqlx 0.9 accepts as injection-safe SQL
macro_rules! product_cols {
    () => {
        "sku, name, description, category, price_cents, stock"
    };
}
macro_rules! order_select { () => { "SELECT o.id, o.customer_name, o.status, o.created_at::text AS created_at,
    COALESCE((SELECT SUM(quantity * unit_price_cents) FROM order_items WHERE order_id = o.id), 0)::bigint AS total_cents
    FROM orders o" } }

// shortcut: fixed result cap with no pagination, add paging if the catalog/order history grows
const LIMIT: i64 = 50;

pub async fn search_products(pool: &PgPool, query: Option<&str>) -> Result<Vec<Product>> {
    let sql = concat!(
        "SELECT ", product_cols!(), " FROM products
         WHERE $1::text IS NULL OR name ILIKE '%' || $1 || '%' OR sku ILIKE '%' || $1 || '%' OR category ILIKE '%' || $1 || '%'
         ORDER BY sku LIMIT $2"
    );
    Ok(sqlx::query_as(sql)
        .bind(query)
        .bind(LIMIT)
        .fetch_all(pool)
        .await?)
}

pub async fn get_product(pool: &PgPool, sku: &str) -> Result<Product> {
    let sql = concat!("SELECT ", product_cols!(), " FROM products WHERE sku = $1");
    match sqlx::query_as(sql).bind(sku).fetch_optional(pool).await? {
        Some(p) => Ok(p),
        None => bail!("unknown SKU '{sku}'"),
    }
}

/// Creates the order and reserves stock atomically: any failing line rolls back the whole order.
pub async fn create_order(
    pool: &PgPool,
    customer_name: &str,
    items: &[(String, i32)],
) -> Result<Order> {
    let customer_name = customer_name.trim();
    if customer_name.is_empty() {
        bail!("customer_name must not be empty");
    }
    if items.is_empty() {
        bail!("an order needs at least one item");
    }
    let mut items = items.to_vec();
    // lock product rows in a fixed order so concurrent orders can't deadlock
    items.sort();
    for w in items.windows(2) {
        if w[0].0 == w[1].0 {
            bail!("SKU '{}' is listed twice; combine it into one line", w[0].0);
        }
    }

    let mut tx = pool.begin().await?;
    let (order_id,): (i64,) =
        sqlx::query_as("INSERT INTO orders (customer_name) VALUES ($1) RETURNING id")
            .bind(customer_name)
            .fetch_one(&mut *tx)
            .await?;

    for (sku, qty) in &items {
        if *qty <= 0 {
            bail!("quantity for '{sku}' must be positive");
        }
        let reserved: Option<(i64, i64)> = sqlx::query_as(
            "UPDATE products SET stock = stock - $2 WHERE sku = $1 AND stock >= $2 RETURNING id, price_cents",
        )
        .bind(sku)
        .bind(qty)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((product_id, price)) = reserved else {
            let stock: Option<(i32,)> = sqlx::query_as("SELECT stock FROM products WHERE sku = $1")
                .bind(sku)
                .fetch_optional(&mut *tx)
                .await?;
            match stock {
                None => bail!("unknown SKU '{sku}'"),
                Some((s,)) => bail!("not enough stock for '{sku}': requested {qty}, available {s}"),
            }
        };
        sqlx::query("INSERT INTO order_items (order_id, product_id, quantity, unit_price_cents) VALUES ($1, $2, $3, $4)")
            .bind(order_id)
            .bind(product_id)
            .bind(qty)
            .bind(price)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    get_order(pool, order_id).await
}

pub async fn get_order(pool: &PgPool, order_id: i64) -> Result<Order> {
    let sql = concat!(order_select!(), " WHERE o.id = $1");
    let Some(mut order): Option<Order> = sqlx::query_as(sql)
        .bind(order_id)
        .fetch_optional(pool)
        .await?
    else {
        bail!("order {order_id} not found");
    };
    order.items = sqlx::query_as(
        "SELECT p.sku, p.name, oi.quantity, oi.unit_price_cents
         FROM order_items oi JOIN products p ON p.id = oi.product_id
         WHERE oi.order_id = $1 ORDER BY p.sku",
    )
    .bind(order_id)
    .fetch_all(pool)
    .await?;
    Ok(order)
}

pub async fn list_orders(
    pool: &PgPool,
    customer_name: Option<&str>,
    status: Option<&str>,
) -> Result<Vec<Order>> {
    let sql = concat!(
        order_select!(),
        " WHERE ($1::text IS NULL OR o.customer_name ILIKE $1) AND ($2::text IS NULL OR o.status = $2)
         ORDER BY o.id DESC LIMIT $3"
    );
    Ok(sqlx::query_as(sql)
        .bind(customer_name)
        .bind(status)
        .bind(LIMIT)
        .fetch_all(pool)
        .await?)
}

/// Cancels a pending order and returns its stock, atomically.
pub async fn cancel_order(pool: &PgPool, order_id: i64) -> Result<Order> {
    let mut tx = pool.begin().await?;
    let cancelled =
        sqlx::query("UPDATE orders SET status = 'cancelled' WHERE id = $1 AND status = 'pending'")
            .bind(order_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
    if cancelled == 0 {
        let status: Option<(String,)> = sqlx::query_as("SELECT status FROM orders WHERE id = $1")
            .bind(order_id)
            .fetch_optional(&mut *tx)
            .await?;
        match status {
            None => bail!("order {order_id} not found"),
            Some((s,)) => bail!("order {order_id} is {s}; only pending orders can be cancelled"),
        }
    }
    sqlx::query(
        "UPDATE products p SET stock = p.stock + oi.quantity
         FROM order_items oi WHERE oi.order_id = $1 AND oi.product_id = p.id",
    )
    .bind(order_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    get_order(pool, order_id).await
}

pub async fn update_stock(pool: &PgPool, sku: &str, delta: i32) -> Result<Product> {
    let sql = concat!(
        "UPDATE products SET stock = stock + $2 WHERE sku = $1 AND stock + $2 >= 0 RETURNING ",
        product_cols!()
    );
    if let Some(p) = sqlx::query_as(sql)
        .bind(sku)
        .bind(delta)
        .fetch_optional(pool)
        .await?
    {
        return Ok(p);
    }
    let current = get_product(pool, sku).await?; // errors with "unknown SKU" if missing
    bail!(
        "stock for '{sku}' would go negative: current {}, delta {delta}",
        current.stock
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seed(pool: &PgPool) {
        sqlx::raw_sql(include_str!("../db/seed.sql"))
            .execute(pool)
            .await
            .unwrap();
    }

    fn items(v: &[(&str, i32)]) -> Vec<(String, i32)> {
        v.iter().map(|(s, q)| (s.to_string(), *q)).collect()
    }

    async fn stock(pool: &PgPool, sku: &str) -> i32 {
        get_product(pool, sku).await.unwrap().stock
    }

    #[sqlx::test]
    async fn order_then_cancel_restores_stock(pool: PgPool) {
        seed(&pool).await;
        let order = create_order(&pool, "Test", &items(&[("KB-001", 2), ("CB-HDMI", 3)]))
            .await
            .unwrap();
        assert_eq!(order.status, "pending");
        assert_eq!(order.items.len(), 2);
        assert_eq!(order.total_cents, 2 * 8999 + 3 * 999);
        assert_eq!(stock(&pool, "KB-001").await, 23);

        cancel_order(&pool, order.id).await.unwrap();
        assert_eq!(stock(&pool, "KB-001").await, 25);
        assert_eq!(stock(&pool, "CB-HDMI").await, 200);
        // second cancel must not restock again
        assert!(cancel_order(&pool, order.id).await.is_err());
        assert_eq!(stock(&pool, "KB-001").await, 25);
    }

    #[sqlx::test]
    async fn failing_line_rolls_back_whole_order(pool: PgPool) {
        seed(&pool).await;
        let orders_before = list_orders(&pool, None, None).await.unwrap().len();
        let err = create_order(&pool, "Test", &items(&[("KB-001", 1), ("DSK-001", 3)]))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("available 2"), "{err}");
        assert_eq!(stock(&pool, "KB-001").await, 25);
        assert_eq!(
            list_orders(&pool, None, None).await.unwrap().len(),
            orders_before
        );

        assert!(
            create_order(&pool, "Test", &items(&[("NOPE", 1)]))
                .await
                .is_err()
        );
        assert!(
            create_order(&pool, "Test", &items(&[("KB-001", 0)]))
                .await
                .is_err()
        );
        assert!(
            create_order(&pool, "Test", &items(&[("KB-001", 1), ("KB-001", 1)]))
                .await
                .is_err()
        );
        assert!(
            create_order(&pool, "  ", &items(&[("KB-001", 1)]))
                .await
                .is_err()
        );
        assert!(create_order(&pool, "Test", &[]).await.is_err());
    }

    #[sqlx::test]
    async fn cancel_only_pending_and_stock_never_negative(pool: PgPool) {
        seed(&pool).await;
        let fulfilled = list_orders(&pool, None, Some("fulfilled")).await.unwrap();
        assert!(cancel_order(&pool, fulfilled[0].id).await.is_err());
        // the seeded pending order already holds 1 KB-001: 26 units exist in total
        let pending = list_orders(&pool, None, Some("pending")).await.unwrap();
        assert_eq!(stock(&pool, "KB-001").await, 25);
        cancel_order(&pool, pending[0].id).await.unwrap();
        assert_eq!(stock(&pool, "KB-001").await, 26);
        assert!(cancel_order(&pool, 999_999).await.is_err());

        assert_eq!(update_stock(&pool, "DSK-001", 5).await.unwrap().stock, 7);
        assert!(update_stock(&pool, "DSK-001", -8).await.is_err());
        assert_eq!(update_stock(&pool, "DSK-001", -7).await.unwrap().stock, 0);
        assert!(update_stock(&pool, "NOPE", 1).await.is_err());
    }

    #[sqlx::test]
    async fn search_and_filters(pool: PgPool) {
        seed(&pool).await;
        assert_eq!(search_products(&pool, None).await.unwrap().len(), 15);
        assert_eq!(
            search_products(&pool, Some("monitor")).await.unwrap().len(),
            3
        );
        assert_eq!(
            list_orders(&pool, Some("alice rossi"), None)
                .await
                .unwrap()
                .len(),
            2
        );
    }
}

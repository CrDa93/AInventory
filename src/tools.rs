use rmcp::handler::server::wrapper::Parameters;
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::db;

#[derive(Clone)]
pub struct Inventory {
    pool: PgPool,
}

#[derive(Deserialize, JsonSchema)]
pub struct SearchArgs {
    /// Text matched against product name, SKU or category (case-insensitive). Omit to list everything.
    query: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SkuArgs {
    /// Product SKU, e.g. "KB-001".
    sku: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct OrderItem {
    pub(crate) sku: String,
    /// Units to order; must be at least 1.
    pub(crate) quantity: i32,
}

#[derive(Deserialize, JsonSchema)]
pub struct CreateOrderArgs {
    pub(crate) customer_name: String,
    /// One line per SKU.
    pub(crate) items: Vec<OrderItem>,
}

#[derive(Deserialize, JsonSchema)]
pub struct OrderIdArgs {
    order_id: i64,
}

#[derive(Deserialize, JsonSchema)]
pub struct ListOrdersArgs {
    /// Exact customer name (case-insensitive).
    pub(crate) customer_name: Option<String>,
    /// One of: pending, cancelled, fulfilled.
    pub(crate) status: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct UpdateStockArgs {
    sku: String,
    /// Units to add (positive) or remove (negative). Stock can never go below zero.
    delta: i32,
}

/// Tool results are JSON text; errors come back as tool errors (is_error) so the model can read and react to them.
fn reply<T: Serialize>(r: anyhow::Result<T>) -> Result<String, String> {
    match r {
        Ok(v) => serde_json::to_string_pretty(&v).map_err(|e| e.to_string()),
        Err(e) => {
            tracing::warn!("tool error: {e:#}");
            Err(format!("{e:#}"))
        }
    }
}

#[tool_router]
impl Inventory {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    #[tool(
        description = "Search the product catalog. Returns SKU, name, category, price (in cents) and current stock.",
        annotations(read_only_hint = true)
    )]
    async fn search_products(
        &self,
        Parameters(a): Parameters<SearchArgs>,
    ) -> Result<String, String> {
        reply(db::search_products(&self.pool, a.query.as_deref()).await)
    }

    #[tool(
        description = "Get one product by SKU, including current stock.",
        annotations(read_only_hint = true)
    )]
    async fn get_product(&self, Parameters(a): Parameters<SkuArgs>) -> Result<String, String> {
        reply(db::get_product(&self.pool, &a.sku).await)
    }

    #[tool(
        description = "Place an order. Stock is reserved atomically: if any line has an unknown SKU or not enough stock, nothing is ordered and the error says why."
    )]
    async fn create_order(
        &self,
        Parameters(a): Parameters<CreateOrderArgs>,
    ) -> Result<String, String> {
        let items: Vec<_> = a.items.into_iter().map(|i| (i.sku, i.quantity)).collect();
        reply(db::create_order(&self.pool, &a.customer_name, &items).await)
    }

    #[tool(
        description = "Get an order with its lines and total (in cents).",
        annotations(read_only_hint = true)
    )]
    async fn get_order(&self, Parameters(a): Parameters<OrderIdArgs>) -> Result<String, String> {
        reply(db::get_order(&self.pool, a.order_id).await)
    }

    #[tool(
        description = "List the 50 most recent orders, optionally filtered by customer name and/or status.",
        annotations(read_only_hint = true)
    )]
    async fn list_orders(
        &self,
        Parameters(a): Parameters<ListOrdersArgs>,
    ) -> Result<String, String> {
        reply(db::list_orders(&self.pool, a.customer_name.as_deref(), a.status.as_deref()).await)
    }

    #[tool(
        description = "Cancel a pending order and return its items to stock. Fulfilled or already-cancelled orders cannot be cancelled.",
        annotations(destructive_hint = true)
    )]
    async fn cancel_order(&self, Parameters(a): Parameters<OrderIdArgs>) -> Result<String, String> {
        reply(db::cancel_order(&self.pool, a.order_id).await)
    }

    // shortcut: any connected client can adjust stock, add an auth/role check before exposing to real customers
    #[tool(
        description = "Adjust a product's stock by a delta (restock or correction). Fails if stock would go below zero.",
        annotations(destructive_hint = true)
    )]
    async fn update_stock(
        &self,
        Parameters(a): Parameters<UpdateStockArgs>,
    ) -> Result<String, String> {
        reply(db::update_stock(&self.pool, &a.sku, a.delta).await)
    }
}

#[tool_handler(
    name = "ainventory",
    instructions = "Inventory and order management. Prices are integer cents. Check stock with search_products/get_product before placing orders; confirm order details with the customer before calling create_order or cancel_order."
)]
impl ServerHandler for Inventory {}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test]
    async fn tools_return_json_or_readable_errors(pool: PgPool) {
        sqlx::raw_sql(include_str!("../db/seed.sql"))
            .execute(&pool)
            .await
            .unwrap();
        let inv = Inventory::new(pool);
        assert_eq!(Inventory::tool_router().list_all().len(), 7);

        let p = inv
            .search_products(Parameters(SearchArgs {
                query: Some("desk".into()),
            }))
            .await
            .unwrap();
        assert!(p.contains("DSK-001"), "{p}");
        let p = inv
            .get_product(Parameters(SkuArgs {
                sku: "KB-001".into(),
            }))
            .await
            .unwrap();
        assert!(p.contains("Mechanical Keyboard"), "{p}");

        let too_many = vec![OrderItem {
            sku: "DSK-001".into(),
            quantity: 99,
        }];
        let args = CreateOrderArgs {
            customer_name: "T".into(),
            items: too_many,
        };
        let err = inv.create_order(Parameters(args)).await.unwrap_err();
        assert!(err.contains("available 2"), "{err}");

        let one = vec![OrderItem {
            sku: "DSK-001".into(),
            quantity: 1,
        }];
        let args = CreateOrderArgs {
            customer_name: "T".into(),
            items: one,
        };
        let order: serde_json::Value =
            serde_json::from_str(&inv.create_order(Parameters(args)).await.unwrap()).unwrap();
        let order_id = order["id"].as_i64().unwrap();

        let got = inv
            .get_order(Parameters(OrderIdArgs { order_id }))
            .await
            .unwrap();
        assert!(got.contains("Standing Desk"), "{got}");
        let list = inv
            .list_orders(Parameters(ListOrdersArgs {
                customer_name: Some("t".into()),
                status: Some("pending".into()),
            }))
            .await
            .unwrap();
        assert!(list.contains(&format!("\"id\": {order_id}")), "{list}");
        inv.cancel_order(Parameters(OrderIdArgs { order_id }))
            .await
            .unwrap();
        let err = inv
            .update_stock(Parameters(UpdateStockArgs {
                sku: "DSK-001".into(),
                delta: -3,
            }))
            .await
            .unwrap_err();
        assert!(err.contains("would go negative"), "{err}");
    }
}

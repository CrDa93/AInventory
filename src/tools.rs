use std::sync::Arc;

use axum::Router;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::db;

#[derive(Clone)]
pub struct Inventory {
    pool: PgPool,
    tool_router: ToolRouter<Self>,
}

/// The only tools served over HTTP, where the caller is an anonymous customer.
/// An allowlist, so a tool added later stays private until someone lists it here.
const CUSTOMER_TOOLS: [&str; 3] = ["search_products", "get_product", "create_order"];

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
            if e.is::<sqlx::Error>() {
                return Err("internal database error".into()); // details only in the log
            }
            Err(format!("{e:#}"))
        }
    }
}

#[tool_router]
impl Inventory {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            tool_router: Self::tool_router(),
        }
    }

    /// Same server with every tool outside CUSTOMER_TOOLS removed.
    fn for_customers(pool: PgPool) -> Self {
        let mut inv = Self::new(pool);
        for tool in inv.tool_router.list_all() {
            if !CUSTOMER_TOOLS.contains(&tool.name.as_ref()) {
                inv.tool_router.remove_route(&tool.name);
            }
        }
        inv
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
    router = self.tool_router,
    name = "ainventory",
    instructions = "Inventory and order management. Prices are integer cents. Check stock with search_products/get_product before placing orders; confirm order details with the customer before placing or cancelling an order."
)]
impl ServerHandler for Inventory {}

/// Customer-facing MCP over HTTP at `/mcp`. Stateless: no session is lost when the container is replaced.
pub fn http_router(pool: PgPool) -> Router {
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        // DNS-rebinding guard; "mcp" is the docker compose service name
        .with_allowed_hosts(["localhost", "127.0.0.1", "mcp"]);
    let inventory = Inventory::for_customers(pool);
    let service = StreamableHttpService::new(
        move || Ok(inventory.clone()),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    Router::new().nest_service("/mcp", service)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    async fn post_mcp(
        pool: &PgPool,
        host: &str,
        method: &str,
        params: &str,
    ) -> (StatusCode, String) {
        let req = Request::post("/mcp")
            .header("Host", host)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2025-06-18")
            .body(Body::from(format!(
                r#"{{"jsonrpc":"2.0","id":1,"method":"{method}","params":{params}}}"#
            )))
            .unwrap();
        let res = http_router(pool.clone()).oneshot(req).await.unwrap();
        let status = res.status();
        let body = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    #[sqlx::test]
    async fn http_exposes_only_customer_tools(pool: PgPool) {
        sqlx::raw_sql(include_str!("../db/seed.sql"))
            .execute(&pool)
            .await
            .unwrap();

        let (_, body) = post_mcp(&pool, "mcp:8070", "tools/list", "{}").await;
        let list: serde_json::Value = serde_json::from_str(&body).unwrap();
        let mut names: Vec<_> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["create_order", "get_product", "search_products"]);

        // hidden tools must also be uncallable, not just unlisted
        let restock = r#"{"name":"update_stock","arguments":{"sku":"KB-001","delta":5}}"#;
        let (_, body) = post_mcp(&pool, "mcp:8070", "tools/call", restock).await;
        assert!(body.contains("\"error\""), "{body}");
        assert_eq!(db::get_product(&pool, "KB-001").await.unwrap().stock, 25);

        let (status, _) = post_mcp(&pool, "evil.example", "tools/list", "{}").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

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

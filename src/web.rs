use axum::extract::{Path, Query, Request, State};
use axum::http::{Method, StatusCode, header::CONTENT_TYPE};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;

use crate::db;
use crate::tools::{CreateOrderArgs, ListOrdersArgs};

/// Business-rule failures (bail! in db.rs) → 422 with the message; database failures → 500, details only in the log.
struct ApiError(anyhow::Error);

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        Self(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if self.0.downcast_ref::<sqlx::Error>().is_some() {
            tracing::error!("database error: {:#}", self.0);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "internal database error" })),
            )
                .into_response()
        } else {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "error": format!("{:#}", self.0) })),
            )
                .into_response()
        }
    }
}

type ApiResult<T> = Result<Json<T>, ApiError>;

fn non_empty(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

#[derive(Deserialize)]
struct SearchQuery {
    q: Option<String>,
}

#[derive(Deserialize)]
struct StockChange {
    delta: i32,
}

async fn search_products(
    State(pool): State<PgPool>,
    Query(p): Query<SearchQuery>,
) -> ApiResult<Vec<db::Product>> {
    Ok(Json(db::search_products(&pool, non_empty(&p.q)).await?))
}

async fn update_stock(
    State(pool): State<PgPool>,
    Path(sku): Path<String>,
    Json(b): Json<StockChange>,
) -> ApiResult<db::Product> {
    Ok(Json(db::update_stock(&pool, &sku, b.delta).await?))
}

async fn list_orders(
    State(pool): State<PgPool>,
    Query(f): Query<ListOrdersArgs>,
) -> ApiResult<Vec<db::Order>> {
    Ok(Json(
        db::list_orders(&pool, non_empty(&f.customer_name), non_empty(&f.status)).await?,
    ))
}

async fn create_order(
    State(pool): State<PgPool>,
    Json(a): Json<CreateOrderArgs>,
) -> ApiResult<db::Order> {
    let items: Vec<_> = a.items.into_iter().map(|i| (i.sku, i.quantity)).collect();
    Ok(Json(
        db::create_order(&pool, &a.customer_name, &items).await?,
    ))
}

async fn get_order(State(pool): State<PgPool>, Path(id): Path<i64>) -> ApiResult<db::Order> {
    Ok(Json(db::get_order(&pool, id).await?))
}

async fn cancel_order(State(pool): State<PgPool>, Path(id): Path<i64>) -> ApiResult<db::Order> {
    Ok(Json(db::cancel_order(&pool, id).await?))
}

/// CSRF guard: browsers can't send a cross-site application/json request without a CORS preflight, and we never grant one.
pub async fn require_json(req: Request, next: Next) -> Response {
    let is_json = req
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    if req.method() != Method::GET && !is_json {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    next.run(req).await
}

pub fn router(pool: PgPool) -> Router {
    Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../web/index.html")) }),
        )
        .route("/api/products", get(search_products))
        .route("/api/products/{sku}/stock", post(update_stock))
        .route("/api/orders", get(list_orders).post(create_order))
        .route("/api/orders/{id}", get(get_order))
        .route("/api/orders/{id}/cancel", post(cancel_order))
        .layer(middleware::from_fn(require_json))
        .with_state(pool)
}

// shortcut: no authentication, so it binds to localhost only; add login before exposing it on a network
pub async fn serve(router: Router, addr: &str) -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("listening on http://{addr}");
    axum::serve(listener, router).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use tower::ServiceExt;

    async fn call(pool: &PgPool, method: &str, uri: &str, json_body: Option<&str>) -> StatusCode {
        let mut req = axum::http::Request::builder().method(method).uri(uri);
        if json_body.is_some() {
            req = req.header(CONTENT_TYPE, "application/json");
        }
        let req = req
            .body(Body::from(json_body.unwrap_or("").to_owned()))
            .unwrap();
        router(pool.clone()).oneshot(req).await.unwrap().status()
    }

    #[sqlx::test]
    async fn http_api_status_codes(pool: PgPool) {
        sqlx::raw_sql(include_str!("../db/seed.sql"))
            .execute(&pool)
            .await
            .unwrap();
        let pending = db::list_orders(&pool, None, Some("pending")).await.unwrap()[0].id;
        let cancel = format!("/api/orders/{pending}/cancel");

        assert_eq!(call(&pool, "GET", "/", None).await, StatusCode::OK);
        assert_eq!(
            call(&pool, "GET", "/api/products?q=monitor", None).await,
            StatusCode::OK
        );
        assert_eq!(
            call(&pool, "GET", "/api/orders?status=&customer_name=", None).await,
            StatusCode::OK
        );
        assert_eq!(
            call(&pool, "GET", "/api/orders/999999", None).await,
            StatusCode::UNPROCESSABLE_ENTITY
        );

        // a cross-site form post can't set a JSON content type, so it must be refused and change nothing
        assert_eq!(
            call(&pool, "POST", &cancel, None).await,
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(
            db::get_order(&pool, pending).await.unwrap().status,
            "pending"
        );
        assert_eq!(
            call(&pool, "POST", &cancel, Some("{}")).await,
            StatusCode::OK
        );
        assert_eq!(
            call(&pool, "POST", &cancel, Some("{}")).await,
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let too_many = r#"{"customer_name":"Web","items":[{"sku":"DSK-001","quantity":99}]}"#;
        assert_eq!(
            call(&pool, "POST", "/api/orders", Some(too_many)).await,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let ok = r#"{"customer_name":"Web","items":[{"sku":"DSK-001","quantity":1}]}"#;
        assert_eq!(
            call(&pool, "POST", "/api/orders", Some(ok)).await,
            StatusCode::OK
        );
        assert_eq!(
            call(
                &pool,
                "POST",
                "/api/products/DSK-001/stock",
                Some(r#"{"delta":-1}"#)
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(
            call(
                &pool,
                "POST",
                "/api/products/DSK-001/stock",
                Some(r#"{"delta":-1}"#)
            )
            .await,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
}

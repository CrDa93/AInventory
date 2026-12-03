mod db;
mod tools;
mod web;

use anyhow::{Context, bail};
use rmcp::ServiceExt;
use tracing_subscriber::EnvFilter;

/// `ainventory [mcp]` serves MCP over stdio; `ainventory mcp-http` serves the customer tools over HTTP;
/// `ainventory web` serves the admin UI over HTTP;
/// `ainventory seed` loads the dummy data (idempotent).
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // stdout carries JSON-RPC only; every log line goes to stderr
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let url =
        std::env::var("DATABASE_URL").context("DATABASE_URL is not set (see .env.example)")?;
    let pool = sqlx::PgPool::connect(&url)
        .await
        .context("connecting to Postgres")?;
    sqlx::migrate!()
        .run(&pool)
        .await
        .context("running migrations")?;

    match std::env::args().nth(1).as_deref() {
        // "mcp" is the explicit form, needed in Docker where the image's default command is "web"
        None | Some("mcp") => {
            tracing::info!("database ready, serving MCP over stdio");
            let service = tools::Inventory::new(pool)
                .serve(rmcp::transport::stdio())
                .await?;
            service.waiting().await?;
        }
        Some("web") => {
            let addr = std::env::var("WEB_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into());
            web::serve(web::router(pool), &addr).await?;
        }
        Some("mcp-http") => {
            let addr = std::env::var("MCP_ADDR").unwrap_or_else(|_| "127.0.0.1:8070".into());
            web::serve(tools::http_router(pool), &addr).await?;
        }
        Some("seed") => {
            sqlx::raw_sql(include_str!("../db/seed.sql"))
                .execute(&pool)
                .await
                .context("loading seed data")?;
            tracing::info!("seed data loaded");
        }
        Some(other) => {
            bail!("unknown command '{other}'; use 'mcp' (default), 'mcp-http', 'web' or 'seed'")
        }
    }
    Ok(())
}

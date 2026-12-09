# AInventory

A dummy inventory and order-management system meant to be operated by AI agents.
One Rust binary backed by PostgreSQL, with four front doors:

- **MCP server over stdio**: lets any MCP-compatible chatbot check stock and create, query or cancel orders through conversation.
- **MCP server over HTTP**: an always-on service for customer-facing agents. It can only search products and place orders.
- **Customer chat page**: an assistant that runs on a local LLM (Ollama), answers through the HTTP MCP server, and places an order only after the customer clicks "Conferma".
- **Admin web UI**: lets a human operator browse products, adjust stock and manage orders in a browser.

How well the chat answers is measured by the evals in [evals/](evals/README.md).

Technical details (architecture, schema, MCP and HTTP reference, containers, CI/CD, design decisions, verification): [docs/TECHNICAL.md](docs/TECHNICAL.md).

## Prerequisites

- Docker Desktop (with Compose v2). This is all you need for the Docker Compose route.
- For local development, also:
  - Rust (stable, edition 2024)
  - `sqlx-cli`: `cargo install sqlx-cli --no-default-features --features postgres,rustls`
  - Git Bash (or any bash) for `scripts/*.sh`

## Run everything with Docker Compose

```bash
docker compose up -d --build        # db → seed (one-shot) → app + mcp + chat
# admin UI → http://127.0.0.1:8081
# customer MCP → http://127.0.0.1:8070/mcp
# customer chat → http://127.0.0.1:8090 (needs Ollama with qwen3:14b)
bash scripts/smoke.sh               # 13 end-to-end checks (HTTP + MCP), read-only
docker compose down                 # stop (add -v to also delete the data)
```

**Ports.** All ports are published on `127.0.0.1` only. Set them in `.env` (copy it from `.env.example`) or in your shell:

| Variable | Default | What it maps |
|---|---|---|
| `WEB_PORT` | `8081` | host port → admin UI (container port 8080). The default isn't 8080 because Docker Desktop/WSL often holds that port on Windows. |
| `MCP_PORT` | `8070` | host port → customer MCP server |
| `CHAT_PORT` | `8090` | host port → customer chat page |
| `POSTGRES_PORT` | `5432` | host port → Postgres |

Example: `WEB_PORT=9000 docker compose up -d`.

**MCP from the container:** `docker compose run --rm -T --no-deps app mcp` speaks MCP over stdio.

## Local development quickstart

```bash
./scripts/db-up.sh                  # Postgres in Docker + migrations + dummy data (safe to re-run)
export DATABASE_URL=postgres://inventory:inventory@localhost:5432/inventory
cargo test                          # 8 tests, each in its own throwaway database
cargo run -- web                    # admin UI → http://127.0.0.1:8080 (override with WEB_ADDR=127.0.0.1:8090)
cargo run -- mcp-http               # customer MCP → http://127.0.0.1:8070/mcp (override with MCP_ADDR)
cargo run -- chat                   # customer chat → http://127.0.0.1:8090 (needs mcp-http and Ollama)
cargo run                           # MCP server on stdio (normally launched by an MCP client)
```

If the compose `app` service is already running, stop it or give `cargo run -- web` a different `WEB_ADDR`.

Register the MCP server with a client (Claude Desktop, Claude Code, …):

```json
{ "mcpServers": { "ainventory": {
    "command": "C:\\path\\to\\AInventory\\target\\debug\\ainventory.exe",
    "env": { "DATABASE_URL": "postgres://inventory:inventory@localhost:5432/inventory" } } } }
```

Reset the database: `docker compose down -v`, then `docker compose up -d` or `./scripts/db-up.sh`.

## CI/CD

GitHub Actions (`.github/workflows/ci.yml`) runs on pushes to `main` and on pull requests:
- format check, clippy, and tests with a coverage gate (≥ 75% of lines)
- a smoke test of the full Docker Compose stack
- on `main` only: publishes the image to `ghcr.io/<owner>/<repo>`

> Local development only: there is no authentication, and the credentials are dummy values.

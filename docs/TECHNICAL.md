# AInventory: technical documentation

Covers Task 1 (database), Task 2 (Rust backend / MCP server), Task 3 (admin frontend), Task 4 (test coverage, containers, CI/CD) and the customer chat on a local LLM.

## Architecture

Customer path:

```
 Browser (customer) ──HTTP──▶ chat ──HTTP (MCP)──▶ mcp ──SQL──▶ PostgreSQL
                               │
                               └──HTTP──▶ Ollama (qwen3:14b on the GPU)
```

Admin and stdio path:

```
 MCP client (chatbot)                     Browser (operator)
        │ JSON-RPC over stdio                     │ HTTP (localhost)
        ▼                                         ▼
 ┌────────────────────── ainventory (one Rust binary) ──────────────────────┐
 │  src/tools.rs   7 MCP tools (rmcp)       src/web.rs   JSON API + web/index.html │
 │                         └──────────┬───────────┘                          │
 │                           src/db.rs  queries + transactions               │
 └──────────────────────────────────┬────────────────────────────────────────┘
                                    ▼
                  PostgreSQL 17 (docker-compose service `db`)
```

| Mode | Command | Transport |
|---|---|---|
| MCP server | `ainventory` or `ainventory mcp` | stdio. **stdout carries JSON-RPC only**; all logs go to stderr. |
| Customer MCP server | `ainventory mcp-http` | Streamable HTTP at `/mcp` on `MCP_ADDR` (default `127.0.0.1:8070`). Stateless, customer tools only. |
| Customer chat | `ainventory chat` | HTTP on `CHAT_ADDR` (default `127.0.0.1:8090`): the page and the agent loop. Needs no database. |
| Admin UI | `ainventory web` | HTTP on `WEB_ADDR` (default `127.0.0.1:8080`) |
| Seed | `ainventory seed` | Loads `db/seed.sql` (idempotent), then exits |

Every mode runs pending `sqlx` migrations on startup first; that's a no-op if they're already applied.

| Env var | Used by | Default |
|---|---|---|
| `DATABASE_URL` | binary, `sqlx-cli`, tests | required (see `.env.example`) |
| `WEB_ADDR` | `ainventory web` (bind address inside the process) | `127.0.0.1:8080`; `0.0.0.0:8080` in the Docker image |
| `MCP_ADDR` | `ainventory mcp-http` (bind address inside the process) | `127.0.0.1:8070`; `0.0.0.0:8070` in the Docker image |
| `CHAT_ADDR` | `ainventory chat` (bind address inside the process) | `127.0.0.1:8090`; `0.0.0.0:8090` in the Docker image |
| `MCP_URL` | `ainventory chat` | `http://127.0.0.1:8070/mcp`; `http://mcp:8070/mcp` in compose |
| `OLLAMA_URL` | `ainventory chat` | `http://127.0.0.1:11434`; `http://host.docker.internal:11434` in compose |
| `OLLAMA_MODEL` | `ainventory chat` | `qwen3:14b` |
| `RUST_LOG` | logging filter | `info` |
| `WEB_PORT` | docker compose: host port for the UI | `8081` |
| `MCP_PORT` | docker compose: host port for the customer MCP server | `8070` |
| `CHAT_PORT` | docker compose: host port for the chat page | `8090` |
| `POSTGRES_PORT` | docker compose: host port for Postgres | `5432` |
| `POSTGRES_USER` / `_PASSWORD` / `_DB` | docker compose | `inventory` |

### Files

| Path | Purpose |
|---|---|
| `docker-compose.yml` | Services `db` → `seed` (one-shot) → `app` + `mcp`; health check; named volume `pgdata` |
| `Dockerfile`, `.dockerignore` | Multi-stage image for the binary |
| `.env.example` | Dummy credentials, `DATABASE_URL`, `WEB_PORT`, `MCP_PORT`. `scripts/db-up.sh` copies it to `.env` (git-ignored). |
| `migrations/0001_schema.sql` | Schema (applied by `sqlx migrate run` and by the binary at startup) |
| `db/seed.sql` | Idempotent dummy data: 15 products, 3 orders |
| `scripts/db-up.sh` | Local dev: start DB only → migrate → seed → print row counts |
| `scripts/smoke.sh` | End-to-end checks against the running compose stack (HTTP + MCP) |
| `.github/workflows/ci.yml` | CI/CD pipeline |
| `src/main.rs` | Logging to stderr, DB pool, migrations, mode selection |
| `src/db.rs` | All SQL, plus database tests |
| `src/tools.rs` | MCP tool definitions, customer allowlist and HTTP transport, plus tests |
| `src/web.rs` | HTTP JSON API, CSRF guard, error mapping, plus an HTTP test |
| `evals/` | Python evals: ask the chat fixed questions several times and grade the answers. See its README. |
| `src/chat.rs` | Customer chat: agent loop (Ollama + MCP client), order confirmation, history checks, plus a test with a fake LLM |
| `web/index.html` | Admin UI: one static page, vanilla JS, embedded in the binary at compile time |
| `web/chat.html` | Customer chat page, same approach |

## Database schema & constraints

| Table | Columns | Constraints |
|---|---|---|
| `products` | `id`, `sku`, `name`, `description`, `category`, `price_cents BIGINT`, `stock INTEGER` | `sku` UNIQUE; `price_cents >= 0`; **`stock >= 0`** |
| `orders` | `id`, `customer_name`, `status`, `created_at TIMESTAMPTZ` | `customer_name <> ''`; `status IN ('pending','cancelled','fulfilled')`, default `pending`; index on `customer_name` |
| `order_items` | `order_id`, `product_id`, `quantity`, `unit_price_cents` | PK `(order_id, product_id)`; `quantity > 0`; FK to `orders` (cascade delete) and `products` |

- Money is stored as integer cents, never floats.
- `unit_price_cents` is copied at order time, so changing a price later doesn't rewrite past orders.
- The seed is **not** a migration, so dummy data can never reach a real database through the migration history. Products use `ON CONFLICT DO NOTHING`; orders are only inserted into an empty `orders` table.

## MCP tools reference

Results are pretty-printed JSON text. Failures come back as tool results with `isError: true` and a readable message (e.g. `not enough stock for 'DSK-001': requested 99, available 2`), so the model can explain them to the customer instead of seeing a protocol error.

| Tool | Arguments | Behaviour |
|---|---|---|
| `search_products` | `query?` | Case-insensitive match on name, SKU or category; max 50 rows. Read-only. |
| `get_product` | `sku` | One product with stock. Read-only. |
| `create_order` | `customer_name`, `items[{sku, quantity}]` | **One transaction**: every line reserves stock or the whole order is rolled back. Rejects empty name, no items, quantity < 1, duplicate SKUs, unknown SKUs. |
| `get_order` | `order_id` | Order, lines and total. Read-only. |
| `list_orders` | `customer_name?`, `status?` | 50 most recent, filtered. Read-only. |
| `cancel_order` | `order_id` | **One transaction**: only `pending` → `cancelled`, stock returned. Repeat cancels fail and never restock twice. |
| `update_stock` | `sku`, `delta` | Adds or removes stock; refuses to go below 0. |

The server also sends `instructions` telling the model that prices are in cents and to confirm with the customer before creating or cancelling orders.

### Customer tools over HTTP

`mcp-http` serves only `search_products`, `get_product` and `create_order`. The list is the `CUSTOMER_TOOLS` allowlist in `src/tools.rs`, so a tool added later stays private until it is listed there. Tools outside it are neither listed nor callable, so no prompt can make the model use them.

- The order-reading tools stay private because nothing yet proves who the customer is.
- Requests are stateless: replacing the container loses no session.
- The `Host` header must be `localhost`, `127.0.0.1` or `mcp` (the compose service name), which blocks DNS rebinding.

### Customer chat (`src/chat.rs`)

For each customer message the browser sends the whole conversation to `POST /api/chat`. The server:

1. checks it: 1 to 30 messages, at most 2000 characters each, only `user` and `assistant` roles, the last one from the customer. So a page can't inject a system prompt or fake tool results;
2. connects to the MCP server and lists its tools (the 3 customer tools);
3. asks Ollama, runs the tools the model picks, and repeats, up to 6 rounds, until the model answers in text.

**Orders need a click.** When the model calls `create_order`, the server does not run it. It checks the lines and prices them with `get_product`, then returns a `proposal` that the page shows with "Conferma" and "Annulla". Only `POST /api/chat/confirm` places the order, and the MCP server checks it again. This is in code because the model, tested locally, placed orders before the customer agreed in 2 runs out of 3 when only the prompt asked it to wait.

Other choices:
- The reply that goes with a proposal is fixed text, because the model's own words often claim the order is already placed.
- An empty answer from the model is retried, within the 6 rounds.
- The model's "thinking" is off (`"think": false`). With it on, the model sometimes put its answer in the thinking field and left the reply empty. Off, answers take about 1 second instead of 6, and the evals pass more often: see [evals/](../evals/README.md).
- The prompt tells the model to always search the catalog before answering about products. Without that rule, and with thinking off, it asked customers for the product code instead.
- Every model step is logged at `debug` level (tool calls, text), so a bad answer can be traced: `RUST_LOG=ainventory=debug`.
- If Ollama or the MCP server can't be reached, the page gets `503` with "L'assistente non è disponibile in questo momento", and the details go to the log.
- The chat has no database credentials. It can only do what the 3 customer tools allow.
- The page is the same kind as the admin UI: one HTML file, `textContent` only, JSON-only POSTs (CSRF guard).

## HTTP API (admin UI)

| Method & path | Body / query | Maps to |
|---|---|---|
| `GET /` | | Admin page |
| `GET /api/products` | `?q=` | `search_products` |
| `POST /api/products/{sku}/stock` | `{"delta": n}` | `update_stock` |
| `GET /api/orders` | `?customer_name=&status=` (empty = no filter) | `list_orders` |
| `POST /api/orders` | `{"customer_name", "items":[{"sku","quantity"}]}` | `create_order` |
| `GET /api/orders/{id}` | | `get_order` |
| `POST /api/orders/{id}/cancel` | `{}` | `cancel_order` |

Status codes:
- `200`: success, with the JSON result.
- `422`: a business-rule failure or invalid JSON, as `{"error": "..."}`.
- `415`: a non-GET request without a JSON content type.
- `500`: a database failure, returned as a generic `{"error":"internal database error"}`. The details go to the log only.

## Containerization

**Image (`Dockerfile`):**
- The build stage uses `rust:1-slim-trixie` and runs `cargo build --release --locked` with BuildKit cache mounts for the registry and `target/`, so rebuilds are incremental.
- The runtime stage is `debian:trixie-slim` with just the binary. It runs as an unprivileged user (UID 65534) and needs no OpenSSL, because TLS is rustls.
- `ENTRYPOINT ["ainventory"]`, `CMD ["web"]`, and `WEB_ADDR=0.0.0.0:8080` inside the container.

**Compose (`docker-compose.yml`)** acts as the local infrastructure-as-code:

```
db (postgres:17-alpine, healthy) ──► seed (ainventory seed, exits 0) ──► app (ainventory web)
                                                                             └──► mcp (ainventory mcp-http) ──► chat (ainventory chat)
```

- `seed` runs the migrations and the idempotent seed, then exits. `app` and `mcp` wait for it to exit successfully (`service_completed_successfully`). `chat` waits for `mcp` to start.
- Every long-running service, `db` included, has `restart: unless-stopped`, so the stack comes back after a reboot.
- `seed`, `app`, `mcp` and `chat` share one image (`ainventory:local`) through the `x-app` YAML anchor.
- Published ports bind to **`127.0.0.1` only**, because there is no authentication:
  - `127.0.0.1:${WEB_PORT:-8081}:8080` for the UI. 8081 is the default because Docker Desktop/WSL often holds 8080 on Windows.
  - `127.0.0.1:${MCP_PORT:-8070}:8070` for the customer MCP server. Other containers use `http://mcp:8070/mcp`.
  - `127.0.0.1:${CHAT_PORT:-8090}:8090` for the chat page. It reaches Ollama on the host through `host.docker.internal`.
  - `127.0.0.1:${POSTGRES_PORT:-5432}:5432` for Postgres. Before Task 4 it was published on every interface.
- `scripts/db-up.sh` still starts only `db`, for running the binary on the host with `cargo run`.
- MCP inside the stack: `docker compose run --rm -T --no-deps app mcp` (stdio).

## CI/CD (`.github/workflows/ci.yml`)

| Job | Trigger | Steps |
|---|---|---|
| `test` | push to `main`, every PR | Postgres 17 service container → `cargo fmt --check` → `cargo clippy --all-targets -D warnings` → `cargo llvm-cov` with **`--fail-under-lines 75`** → coverage summary in the job summary, `lcov.info` uploaded as an artifact |
| `docker` | after `test` | `docker compose up -d --build --wait db app mcp chat` → `scripts/smoke.sh` → logs on failure → `down -v`. **On push to `main` only:** build and push to `ghcr.io/<owner>/<repo>` tagged `latest` and `sha-<short>`, using the built-in `GITHUB_TOKEN` (`packages: write`). |

**Coverage at the time of writing:** 8 tests, 79% of lines overall.
- `db.rs` 100%, `tools.rs` 97%, `web.rs` 88%, `chat.rs` 82%.
- `main.rs` 0%: it's startup wiring, exercised only by the smoke test, which isn't measured.

**What `scripts/smoke.sh` checks:** the UI page loads, product search works, the CSRF guard returns 415, an oversell is rejected, and over MCP stdio in the container: `initialize`, 7 tools listed, a tool call works, and stdout is pure JSON. Over MCP HTTP: exactly the 3 customer tools are listed, a call works, and `update_stock` is refused. Chat: the page loads and a forged `system` message is refused. CI has no LLM, so the conversation itself is covered by the test with a fake LLM. It asks `docker compose port` for the published port, so any `WEB_PORT` works.

## Design decisions

- **One binary, one data layer.** The MCP tools and the HTTP API are thin wrappers over `db.rs`, so the stock and order rules exist in exactly one place. Seeding is a subcommand of the same binary, so the image needs no `psql` or `sqlx-cli`.
- **Official MCP SDK (`rmcp`).** It handles the JSON-RPC framing, the handshake and the tool input schemas (generated from the argument structs via `schemars`).
- **No overselling under concurrency.** Stock is reduced with `UPDATE … SET stock = stock - $q WHERE sku = $s AND stock >= $q`, so the check and the decrement happen in one statement. The `CHECK (stock >= 0)` constraint is the last line of defence.
- **No deadlocks between concurrent orders.** Order lines are processed in SKU order, so two transactions always lock rows in the same order.
- **SQL injection.** Every value is a bind parameter. sqlx 0.9 only accepts `&'static str` SQL, so shared fragments are joined with `concat!` at compile time.
- **CSRF.** Mutating endpoints require `Content-Type: application/json`. Browsers can't send that cross-site without a CORS preflight, and the server never grants one.
- **XSS.** The UI inserts all data via `textContent`, never `innerHTML`. Customer names arrive from chat users.
- **No frontend build step.** One HTML file with plain JS, embedded with `include_str!`. Upgrade to a framework if the UI grows beyond a few screens.
- **Errors.** Business errors carry readable messages. Database errors are logged, and their details aren't sent to HTTP clients or to the MCP model.
- **Tests use real Postgres.** Each `#[sqlx::test]` gets a fresh throwaway database with migrations applied, so transactions and constraints are tested for real rather than mocked.

## Known limits (shortcuts)

- No authentication or roles. Any stdio MCP client can call `update_stock` and `cancel_order`, any HTTP MCP client or chat visitor can place orders and use the GPU without a rate limit, and the web UI relies only on binding to localhost. DNS-rebinding attacks aren't mitigated. Add auth before any non-local use.
- The model can still get facts wrong. In local tests with `qwen3:14b`, 1 answer out of 17 mixed up the prices of the listed products. Orders are safe, because the confirmation card is priced by the server, but a product answer can be wrong. The evals measure how often: see [evals/](../evals/README.md).
- Asked for an order without a name, the model once used the message text as the customer name (1 eval run out of 5). The confirmation card shows the name, so nothing is ordered unless the customer accepts it.
- Lists are capped at 50 rows with no paging.
- No tool or endpoint marks an order `fulfilled`.
- No cloud IaC (Terraform or similar) and no deploy step after publishing the image. The target infrastructure is still an open spike, and Compose is the only environment definition.
- Credentials are dummy values in `.env.example` and in the CI workflow. A real deployment needs a secret store.

## Verification

Run from Git Bash in the repo root.

```bash
# Task 1: database (local dev)
./scripts/db-up.sh                      # ends with products 15 | orders 3 | order_items 6
./scripts/db-up.sh                      # same counts (idempotent)
docker compose exec db psql -U inventory -c "UPDATE products SET stock = -1 WHERE sku='KB-001';"   # must fail: check constraint

export DATABASE_URL=postgres://inventory:inventory@localhost:5432/inventory

# Tasks 2-4: tests, lint, coverage (the same gates as CI)
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test                              # 8 passed: 4 db.rs, 2 tools.rs, 1 web.rs, 1 chat.rs
cargo llvm-cov --summary-only --fail-under-lines 75   # needs: rustup component add llvm-tools-preview; cargo install cargo-llvm-cov

# Task 2: MCP over stdio; stdout must be JSON-RPC only
cargo build
{ printf '%s\n' \
'{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"0"}}}' \
'{"jsonrpc":"2.0","method":"notifications/initialized"}' \
'{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
'{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"create_order","arguments":{"customer_name":"Smoke","items":[{"sku":"DSK-001","quantity":99}]}}}'; sleep 2; } \
| ./target/debug/ainventory.exe 2>stderr.log
# expect 3 JSON lines: serverInfo "ainventory", 7 tools, isError:true "available 2"

# Task 3: admin UI from the host
WEB_ADDR=127.0.0.1:8090 cargo run -- web    # open http://127.0.0.1:8090

# Task 4: full stack in Docker
docker compose up -d --build            # db, seed (Exited 0), app, mcp
docker compose ps -a                    # app → 127.0.0.1:8081->8080
bash scripts/smoke.sh                   # 13 × "ok", exit code 0
WEB_PORT=8082 docker compose up -d app  # port override → app moves to 127.0.0.1:8082
bash scripts/smoke.sh                   # still 13 × ok (asks compose for the actual port)

# Fresh stack on an empty volume, isolated from your data:
COMPOSE_PROJECT_NAME=ainv-fresh POSTGRES_PORT=55432 WEB_PORT=8083 MCP_PORT=8073 CHAT_PORT=8093 docker compose up -d --wait db app mcp chat
COMPOSE_PROJECT_NAME=ainv-fresh bash scripts/smoke.sh
COMPOSE_PROJECT_NAME=ainv-fresh docker compose down -v
```

Manual UI check:
1. Search "monitor": 3 rows.
2. Press "Add to order" on two products, enter a customer, press "Place order". You should see "Order #N placed", the detail table, and the stock going down.
3. Press "Cancel" on that order and confirm. The stock goes back.
4. Adjust a product's stock by -999. You should get a red "would go negative" message, and nothing changes.

CI is verified by pushing a branch and opening a PR: the `test` and `docker` jobs must pass. The image push happens only on `main`.

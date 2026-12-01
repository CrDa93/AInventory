#!/usr/bin/env bash
# Start Postgres, apply sqlx migrations, load dummy data. Safe to re-run.
set -euo pipefail
cd "$(dirname "$0")/.."

[ -f .env ] || cp .env.example .env
set -a; . ./.env; set +a

command -v sqlx >/dev/null || {
  echo "sqlx-cli missing: cargo install sqlx-cli --no-default-features --features postgres,rustls" >&2
  exit 1
}

docker compose up -d --wait db
sqlx migrate run
docker compose exec -T db psql -v ON_ERROR_STOP=1 -q -U "$POSTGRES_USER" -d "$POSTGRES_DB" < db/seed.sql
docker compose exec -T db psql -U "$POSTGRES_USER" -d "$POSTGRES_DB" -c \
  "SELECT (SELECT count(*) FROM products) AS products, (SELECT count(*) FROM orders) AS orders, (SELECT count(*) FROM order_items) AS order_items;"

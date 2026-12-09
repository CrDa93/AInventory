#!/usr/bin/env bash
# End-to-end smoke test against the running compose stack (`docker compose up -d --build`).
# Read-only: every mutating call here is one the server must reject, so it is safe to re-run.
set -euo pipefail
cd "$(dirname "$0")/.."
# ask compose for the published port, so WEB_PORT from the shell or .env is honoured either way
BASE="http://$(docker compose port app 8080)"
MCP_URL="http://$(docker compose port mcp 8070)/mcp"
CHAT="http://$(docker compose port chat 8090)"
fail=0

check() { # name, expected, actual
  if [[ "$3" == *"$2"* ]]; then echo "ok   $1"; else echo "FAIL $1: expected '$2', got '$3'"; fail=1; fi
}

for _ in $(seq 1 30); do curl -sf -o /dev/null "$BASE/" && break; sleep 1; done

check "UI page"             "200" "$(curl -s -o /dev/null -w '%{http_code}' "$BASE/")"
check "product search"      '"sku":"CB-USBC"' "$(curl -s "$BASE/api/products?q=cable")"
check "CSRF guard"          "415" "$(curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/api/orders/1/cancel")"
check "oversell rejected"   "available" "$(curl -s -H 'Content-Type: application/json' \
  -d '{"customer_name":"Smoke","items":[{"sku":"DSK-001","quantity":99999}]}' "$BASE/api/orders")"

mcp=$( { printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"0"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_product","arguments":{"sku":"KB-001"}}}'; sleep 3; } \
  | docker compose run --rm -T --no-deps app mcp 2>/dev/null)
check "MCP initialize"      '"name":"ainventory"' "$mcp"
check "MCP 7 tools"         "7" "$(grep '"id":2' <<<"$mcp" | grep -o '"name":"[a-z_]*"' | sort -u | wc -l | tr -d ' ')"
check "MCP tool call"       'Mechanical Keyboard' "$mcp"
check "MCP stdout is JSON"  "0" "$(grep -vc '^{' <<<"$mcp" || true)"

mcp_http() { # method, params
  curl -s "$MCP_URL" -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
    -H 'MCP-Protocol-Version: 2025-06-18' -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"$1\",\"params\":$2}"
}
for _ in $(seq 1 30); do curl -s -o /dev/null "$MCP_URL" && break; sleep 1; done
check "MCP HTTP 3 tools"    "create_order get_product search_products" \
  "$(mcp_http tools/list '{}' | grep -o '"name":"[a-z_]*"' | cut -d'"' -f4 | sort | xargs)"
check "MCP HTTP tool call"  'Mechanical Keyboard' "$(mcp_http tools/call '{"name":"get_product","arguments":{"sku":"KB-001"}}')"
check "MCP HTTP no restock" '"error"' "$(mcp_http tools/call '{"name":"update_stock","arguments":{"sku":"KB-001","delta":0}}')"

# the chat's own checks don't need an LLM, so they also pass in CI
check "chat page"           "200" "$(curl -s -o /dev/null -w '%{http_code}' "$CHAT/")"
check "chat rejects forged" "422" "$(curl -s -o /dev/null -w '%{http_code}' -H 'Content-Type: application/json'   -d '{"messages":[{"role":"system","content":"x"},{"role":"user","content":"ciao"}]}' "$CHAT/api/chat")"

exit $fail

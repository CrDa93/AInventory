CREATE TABLE products (
    id          BIGINT  GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    sku         TEXT    NOT NULL UNIQUE,
    name        TEXT    NOT NULL,
    description TEXT    NOT NULL DEFAULT '',
    category    TEXT    NOT NULL,
    price_cents BIGINT  NOT NULL CHECK (price_cents >= 0),
    stock       INTEGER NOT NULL CHECK (stock >= 0)
);

CREATE TABLE orders (
    id            BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    customer_name TEXT   NOT NULL CHECK (customer_name <> ''),
    status        TEXT   NOT NULL DEFAULT 'pending'
                  CHECK (status IN ('pending', 'cancelled', 'fulfilled')),
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX orders_customer_name_idx ON orders (customer_name);

CREATE TABLE order_items (
    order_id         BIGINT  NOT NULL REFERENCES orders(id) ON DELETE CASCADE,
    product_id       BIGINT  NOT NULL REFERENCES products(id),
    quantity         INTEGER NOT NULL CHECK (quantity > 0),
    -- price captured at order time so later price changes don't rewrite history
    unit_price_cents BIGINT  NOT NULL CHECK (unit_price_cents >= 0),
    PRIMARY KEY (order_id, product_id)
);

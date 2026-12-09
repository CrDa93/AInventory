-- Dummy data. Idempotent: safe to run repeatedly.
BEGIN;

INSERT INTO products (sku, name, description, category, price_cents, stock) VALUES
    ('KB-001',  'Mechanical Keyboard', 'Tenkeyless, brown switches',    'peripherals',  8999,  26),
    ('MS-001',  'Wireless Mouse',      'Ergonomic, 2.4GHz + Bluetooth', 'peripherals',  3499,  61),
    ('MS-002',  'Gaming Mouse',        '16k DPI, RGB',                  'peripherals',  5999,   0),
    ('HS-001',  'USB Headset',         'Noise-cancelling mic',          'audio',        4999,  18),
    ('SP-001',  'Desk Speakers',       '2.0 stereo, 30W',               'audio',        7999,   7),
    ('MN-024',  '24" Monitor',         '1080p IPS, 75Hz',               'displays',    14999,  12),
    ('MN-027',  '27" Monitor',         '1440p IPS, 144Hz',              'displays',    29999,   4),
    ('ARM-001', 'Monitor Arm',         'Single, gas spring',            'displays',     3999,  30),
    ('CB-HDMI', 'HDMI Cable 2m',       'HDMI 2.1',                      'cables',        999, 200),
    ('CB-USBC', 'USB-C Cable 1m',      '100W PD',                       'cables',       1299, 150),
    ('HUB-001', 'USB-C Hub',           '7-in-1, HDMI + SD + 3x USB-A',  'accessories',  4499,  22),
    ('WC-001',  'Webcam 1080p',        'Autofocus, privacy shutter',    'accessories',  5999,   9),
    ('LMP-001', 'LED Desk Lamp',       'Dimmable, USB charging port',   'office',       2999,  40),
    ('CHR-001', 'Office Chair',        'Mesh back, lumbar support',     'office',      19999,   3),
    ('DSK-001', 'Standing Desk',       'Electric, 140x70cm',            'office',      39999,   2)
ON CONFLICT (sku) DO NOTHING;

-- Sample orders: only seeded into an empty orders table.
DO $$
DECLARE oid BIGINT;
BEGIN
    IF EXISTS (SELECT 1 FROM orders) THEN RETURN; END IF;

    INSERT INTO orders (customer_name, status) VALUES ('Alice Rossi', 'pending') RETURNING id INTO oid;
    INSERT INTO order_items (order_id, product_id, quantity, unit_price_cents)
    SELECT oid, p.id, v.qty, p.price_cents
    FROM (VALUES ('KB-001', 1), ('MS-001', 1)) AS v(sku, qty) JOIN products p ON p.sku = v.sku;
    -- a pending order holds its stock, so cancelling it must not create units from nothing
    UPDATE products SET stock = stock - 1 WHERE sku IN ('KB-001', 'MS-001');

    INSERT INTO orders (customer_name, status) VALUES ('Bruno Bianchi', 'fulfilled') RETURNING id INTO oid;
    INSERT INTO order_items (order_id, product_id, quantity, unit_price_cents)
    SELECT oid, p.id, v.qty, p.price_cents
    FROM (VALUES ('MN-027', 2), ('CB-HDMI', 2), ('ARM-001', 2)) AS v(sku, qty) JOIN products p ON p.sku = v.sku;

    INSERT INTO orders (customer_name, status) VALUES ('Alice Rossi', 'cancelled') RETURNING id INTO oid;
    INSERT INTO order_items (order_id, product_id, quantity, unit_price_cents)
    SELECT oid, p.id, 1, p.price_cents FROM products p WHERE p.sku = 'CHR-001';
END $$;

COMMIT;

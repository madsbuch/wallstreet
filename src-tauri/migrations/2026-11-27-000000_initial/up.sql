-- Wallstreet's data, settings and API keys included. Money is øre and
-- quantities are micro-units, as integers; rates are micro-DKK per unit.

CREATE TABLE meta (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);

CREATE TABLE transactions (
    key TEXT PRIMARY KEY NOT NULL,
    nordnet_id TEXT NOT NULL,
    depot TEXT NOT NULL,
    trade_date TEXT NOT NULL,
    booking_date TEXT NOT NULL,
    kind TEXT NOT NULL,
    raw_type TEXT NOT NULL,
    name TEXT NOT NULL,
    isin TEXT NOT NULL,
    instrument_type TEXT NOT NULL,
    qty BIGINT NOT NULL,
    qty_signed BIGINT NOT NULL,
    total_qty BIGINT,
    purchase_value BIGINT,
    verification TEXT NOT NULL,
    amount BIGINT NOT NULL,
    currency TEXT NOT NULL,
    fees BIGINT NOT NULL,
    cancelled BOOLEAN NOT NULL,
    text TEXT NOT NULL
);
CREATE INDEX transactions_isin ON transactions (isin);
CREATE INDEX transactions_depot ON transactions (depot);

CREATE TABLE imports (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    file_name TEXT NOT NULL,
    imported_at BIGINT NOT NULL,
    rows INTEGER NOT NULL,
    added INTEGER NOT NULL,
    updated INTEGER NOT NULL
);

CREATE TABLE positivliste (
    isin TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL
);

CREATE TABLE classification_overrides (
    isin TEXT PRIMARY KEY NOT NULL,
    classification TEXT NOT NULL
);

CREATE TABLE depots (
    depot TEXT PRIMARY KEY NOT NULL,
    kind TEXT,
    label TEXT
);

CREATE TABLE manual_prices (
    isin TEXT NOT NULL,
    year INTEGER NOT NULL,
    price BIGINT NOT NULL,
    note TEXT,
    PRIMARY KEY (isin, year)
);

CREATE TABLE manual_fx_rates (
    currency TEXT NOT NULL,
    year INTEGER NOT NULL,
    rate BIGINT NOT NULL,
    PRIMARY KEY (currency, year)
);

CREATE TABLE transfer_costs (
    tx_key TEXT PRIMARY KEY NOT NULL,
    cost BIGINT NOT NULL
);

CREATE TABLE symbols (
    isin TEXT PRIMARY KEY NOT NULL,
    symbol TEXT NOT NULL,
    exchange TEXT NOT NULL,
    currency TEXT NOT NULL,
    name TEXT NOT NULL,
    manual BOOLEAN NOT NULL
);

CREATE TABLE market_prices (
    isin TEXT NOT NULL,
    year INTEGER NOT NULL,
    price BIGINT NOT NULL,
    native DOUBLE NOT NULL,
    currency TEXT NOT NULL,
    fx DOUBLE NOT NULL,
    date TEXT NOT NULL,
    symbol TEXT NOT NULL,
    PRIMARY KEY (isin, year)
);

CREATE TABLE fx_reference (
    currency TEXT NOT NULL,
    date TEXT NOT NULL,
    rate BIGINT NOT NULL,
    PRIMARY KEY (currency, date)
);

CREATE TABLE fx_fetched (
    currency TEXT NOT NULL,
    year INTEGER NOT NULL,
    fetched_at BIGINT NOT NULL,
    PRIMARY KEY (currency, year)
);

-- Settings, API keys included (never sent to the interface).
CREATE TABLE settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);

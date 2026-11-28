-- Sync (Tandem). The first four tables are sync's own bookkeeping, local to this
-- device: never synced (tandem.SYN-15), hidden from the analyst (ANL-5). The
-- devices of the collection are a table like any other, and sync.

-- This device's clock: a hybrid logical clock (milliseconds << 16, plus a
-- counter), the number of the last change recorded here, this device's id, and
-- whether changes are being applied from another device (then the triggers
-- record nothing).
CREATE TABLE tandem_clock (
    id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
    hlc BIGINT NOT NULL,
    seq BIGINT NOT NULL,
    site TEXT NOT NULL,
    applying INTEGER NOT NULL
);
INSERT INTO tandem_clock (id, hlc, seq, site, applying) VALUES (1, 0, 0, '', 0);

-- The latest state of every row of every synced table: when and where it last
-- changed, the number of that change here, whether it is deleted, and its values
-- as JSON. `prev_*` hold the state a row had before it was deleted, until that
-- deletion is sent or overwritten, so a row deleted and written back unchanged in
-- the same save keeps its state.
CREATE TABLE tandem_rows (
    tbl TEXT NOT NULL,
    pk TEXT NOT NULL,
    hlc BIGINT NOT NULL,
    site TEXT NOT NULL,
    seq BIGINT NOT NULL,
    deleted INTEGER NOT NULL,
    val TEXT NOT NULL,
    prev_hlc BIGINT,
    prev_site TEXT,
    prev_seq BIGINT,
    PRIMARY KEY (tbl, pk)
);
CREATE INDEX tandem_rows_seq ON tandem_rows (seq);

-- This device: the collection it is in, its Noise key pair and its name.
CREATE TABLE tandem_device (
    id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
    collection TEXT NOT NULL,
    secret_key TEXT NOT NULL,
    public_key TEXT NOT NULL
);

-- What this device knows of the others: the device id each last had, how far
-- this device has pulled its changes, where it was last found, and when the two
-- last reached each other.
CREATE TABLE tandem_peers (
    public_key TEXT PRIMARY KEY NOT NULL,
    device_id TEXT NOT NULL,
    pulled_seq BIGINT NOT NULL,
    addresses TEXT NOT NULL,
    last_synced BIGINT,
    last_reached_us BIGINT,
    last_error TEXT
);

-- The devices of the collection, by the public key each proves in the handshake.
CREATE TABLE tandem_members (
    public_key TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    added_at BIGINT NOT NULL
);

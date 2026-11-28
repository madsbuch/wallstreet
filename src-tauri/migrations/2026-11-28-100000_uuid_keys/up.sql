-- Rows the app gives a made-up key get a UUIDv7 id instead of an integer, so rows
-- made on different devices never collide (SNC-3, Tandem's groundwork). The ids are
-- made from each row's time, in the order of the old ids, and every reference to
-- an old id (an analyst change's item, a chat item's change) follows it.

CREATE TEMP TABLE new_ids (tbl TEXT NOT NULL, old INTEGER NOT NULL, new TEXT NOT NULL, PRIMARY KEY (tbl, old));

-- A UUIDv7 from milliseconds `ms`: 48 bits of time, version 7, random bits.
INSERT INTO new_ids (tbl, old, new)
SELECT tbl, id, lower(printf('%08x-%04x-7%03x-%04x-%012x',
    ms >> 16, ms & 65535, abs(random()) % 4096, 32768 | (abs(random()) % 16384), abs(random()) % 281474976710656))
FROM (
    SELECT 'imports' AS tbl, id, imported_at * 1000 + ROW_NUMBER() OVER (PARTITION BY imported_at ORDER BY id) AS ms FROM imports
    UNION ALL
    SELECT 'chat_messages', id, created_at * 1000 + ROW_NUMBER() OVER (PARTITION BY created_at ORDER BY id) FROM chat_messages
    UNION ALL
    SELECT 'chat_items', id, created_at * 1000 + ROW_NUMBER() OVER (PARTITION BY created_at ORDER BY id) FROM chat_items
    UNION ALL
    SELECT 'analyst_changes', id, created_at * 1000 + ROW_NUMBER() OVER (PARTITION BY created_at ORDER BY id) FROM analyst_changes
);

CREATE TABLE imports_new (
    id TEXT PRIMARY KEY NOT NULL,
    file_name TEXT NOT NULL,
    imported_at BIGINT NOT NULL,
    rows INTEGER NOT NULL,
    added INTEGER NOT NULL,
    updated INTEGER NOT NULL
);
INSERT INTO imports_new
SELECT n.new, i.file_name, i.imported_at, i.rows, i.added, i.updated
FROM imports i JOIN new_ids n ON n.tbl = 'imports' AND n.old = i.id;
DROP TABLE imports;
ALTER TABLE imports_new RENAME TO imports;

CREATE TABLE chat_messages_new (
    id TEXT PRIMARY KEY NOT NULL,
    chat_id TEXT NOT NULL,
    body TEXT NOT NULL,
    model TEXT,
    created_at BIGINT NOT NULL
);
INSERT INTO chat_messages_new
SELECT n.new, m.chat_id, m.body, m.model, m.created_at
FROM chat_messages m JOIN new_ids n ON n.tbl = 'chat_messages' AND n.old = m.id;
DROP TABLE chat_messages;
ALTER TABLE chat_messages_new RENAME TO chat_messages;
CREATE INDEX chat_messages_chat ON chat_messages (chat_id, id);

-- A chat item showing a change carries the change's id in its JSON.
CREATE TABLE chat_items_new (
    id TEXT PRIMARY KEY NOT NULL,
    chat_id TEXT NOT NULL,
    body TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
INSERT INTO chat_items_new
SELECT n.new, c.chat_id,
    CASE WHEN json_extract(c.body, '$.kind') IN ('change', 'proposal')
        THEN coalesce(json_set(c.body, '$.id',
            (SELECT x.new FROM new_ids x WHERE x.tbl = 'analyst_changes' AND x.old = json_extract(c.body, '$.id'))), c.body)
        ELSE c.body END,
    c.created_at
FROM chat_items c JOIN new_ids n ON n.tbl = 'chat_items' AND n.old = c.id;
DROP TABLE chat_items;
ALTER TABLE chat_items_new RENAME TO chat_items;
CREATE INDEX chat_items_chat ON chat_items (chat_id, id);

CREATE TABLE analyst_changes_new (
    id TEXT PRIMARY KEY NOT NULL,
    chat_id TEXT NOT NULL,
    item_id TEXT,
    action TEXT NOT NULL,
    before TEXT NOT NULL,
    after TEXT,
    state TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
INSERT INTO analyst_changes_new
SELECT n.new, a.chat_id,
    (SELECT x.new FROM new_ids x WHERE x.tbl = 'chat_items' AND x.old = a.item_id),
    a.action, a.before, a.after, a.state, a.created_at
FROM analyst_changes a JOIN new_ids n ON n.tbl = 'analyst_changes' AND n.old = a.id;
DROP TABLE analyst_changes;
ALTER TABLE analyst_changes_new RENAME TO analyst_changes;

DROP TABLE new_ids;

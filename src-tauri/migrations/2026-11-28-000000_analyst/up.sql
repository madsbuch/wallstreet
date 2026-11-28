-- The analyst's chats (counsel.CHT-7): each chat, every message as sent to and
-- received from the model (with the model that wrote each answer), what the chat
-- shows, and the changes the analyst made or proposed, with what undo restores.
-- All hidden from the analyst's own SQL.

CREATE TABLE chats (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);

-- The conversation as the model sees it: one OpenRouter message (JSON) per row.
CREATE TABLE chat_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    chat_id TEXT NOT NULL,
    body TEXT NOT NULL,
    model TEXT,
    created_at BIGINT NOT NULL
);
CREATE INDEX chat_messages_chat ON chat_messages (chat_id, id);

-- The chat as the user sees it: one item (JSON) per row.
CREATE TABLE chat_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    chat_id TEXT NOT NULL,
    body TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE INDEX chat_items_chat ON chat_items (chat_id, id);

-- A change the analyst made (state done/undone) or proposed (proposed/confirmed/
-- declined): the action, and the affected data before and after it, as JSON.
CREATE TABLE analyst_changes (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    chat_id TEXT NOT NULL,
    item_id BIGINT,
    action TEXT NOT NULL,
    before TEXT NOT NULL,
    after TEXT,
    state TEXT NOT NULL,
    created_at BIGINT NOT NULL
);

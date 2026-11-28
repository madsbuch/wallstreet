//! The analyst's chats, kept in the app's database: each chat, the conversation as
//! the model sees it, what the chat shows, and the changes the analyst made or
//! proposed. Written directly through Diesel as things happen, so a chat that is
//! stopped or closed keeps everything up to that point.

use diesel::prelude::*;
use diesel::sql_types::BigInt;
use diesel::sqlite::SqliteConnection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::schema::{analyst_changes, chat_items, chat_messages, chats};

type DbResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    format!("Database: {e}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeState {
    Done,
    Undone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProposalState {
    Proposed,
    Confirmed,
    Declined,
}

/// Why a request to OpenRouter failed, told apart so the chat can say what to do.
// Spec: counsel.AGT-4
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorKind {
    Key,
    Credit,
    RateLimit,
    Model,
    Network,
    TooLong,
    Other,
}

/// One thing the chat shows.
// Spec: counsel.CHT-3, counsel.DAT-9, counsel.ACT-5, counsel.ACT-6
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ChatItem {
    User { text: String },
    Assistant { text: String, model: String, stopped: bool },
    Query { sql: String, row_count: usize, columns: Vec<String>, rows: Vec<Vec<Value>>, truncated: bool, error: Option<String> },
    Change { id: i64, summary: String, path: Option<String>, state: ChangeState },
    Proposal { id: i64, summary: String, lost: String, state: ProposalState },
    Open { path: String },
    Error { error_kind: ErrorKind, message: String },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSummary {
    pub id: String,
    pub title: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Chat {
    pub id: String,
    pub title: Option<String>,
    pub items: Vec<ChatItem>,
}

/// A change the analyst made or proposed.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangeRecord {
    pub id: i64,
    pub chat_id: String,
    pub item_id: Option<i64>,
    pub action: Value,
    pub before: Value,
    pub after: Option<Value>,
    pub state: String,
}

fn last_id(c: &mut SqliteConnection) -> QueryResult<i64> {
    diesel::select(diesel::dsl::sql::<BigInt>("last_insert_rowid()")).get_result(c)
}

/// A new, unique chat id.
pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{nanos:x}-{:x}", N.fetch_add(1, Ordering::Relaxed))
}

pub fn create(c: &mut SqliteConnection, id: &str, now: i64) -> DbResult<()> {
    diesel::insert_into(chats::table)
        .values((chats::id.eq(id), chats::created_at.eq(now), chats::updated_at.eq(now)))
        .execute(c)
        .map_err(err)?;
    Ok(())
}

pub fn exists(c: &mut SqliteConnection, id: &str) -> DbResult<bool> {
    let n: i64 = chats::table.filter(chats::id.eq(id)).count().get_result(c).map_err(err)?;
    Ok(n > 0)
}

pub fn touch(c: &mut SqliteConnection, id: &str, now: i64) -> DbResult<()> {
    diesel::update(chats::table.filter(chats::id.eq(id))).set(chats::updated_at.eq(now)).execute(c).map_err(err)?;
    Ok(())
}

pub fn title(c: &mut SqliteConnection, id: &str) -> DbResult<Option<String>> {
    chats::table.filter(chats::id.eq(id)).select(chats::title).first::<Option<String>>(c).optional().map_err(err).map(Option::flatten)
}

pub fn rename(c: &mut SqliteConnection, id: &str, title: &str) -> DbResult<()> {
    let title = title.trim();
    if title.is_empty() {
        return Err("A chat's title can't be empty.".into());
    }
    let n = diesel::update(chats::table.filter(chats::id.eq(id))).set(chats::title.eq(title)).execute(c).map_err(err)?;
    if n == 0 {
        return Err("There is no such chat.".into());
    }
    Ok(())
}

/// A chat and everything in it, in one transaction.
// Spec: counsel.CHT-4
pub fn delete(c: &mut SqliteConnection, id: &str) -> DbResult<()> {
    c.transaction::<_, diesel::result::Error, _>(|c| {
        diesel::delete(chat_messages::table.filter(chat_messages::chat_id.eq(id))).execute(c)?;
        diesel::delete(chat_items::table.filter(chat_items::chat_id.eq(id))).execute(c)?;
        diesel::delete(analyst_changes::table.filter(analyst_changes::chat_id.eq(id))).execute(c)?;
        diesel::delete(chats::table.filter(chats::id.eq(id))).execute(c)?;
        Ok(())
    })
    .map_err(err)
}

/// Every chat, most recently used first.
pub fn list(c: &mut SqliteConnection) -> DbResult<Vec<ChatSummary>> {
    Ok(chats::table
        .order((chats::updated_at.desc(), chats::created_at.desc()))
        .select((chats::id, chats::title, chats::updated_at))
        .load::<(String, Option<String>, i64)>(c)
        .map_err(err)?
        .into_iter()
        .map(|(id, title, updated_at)| ChatSummary { id, title, updated_at })
        .collect())
}

/// A chat with all it shows.
// Spec: counsel.CHT-3
pub fn load(c: &mut SqliteConnection, id: &str) -> DbResult<Chat> {
    let title = chats::table
        .filter(chats::id.eq(id))
        .select(chats::title)
        .first::<Option<String>>(c)
        .optional()
        .map_err(err)?
        .ok_or("There is no such chat.")?;
    let items = chat_items::table
        .filter(chat_items::chat_id.eq(id))
        .order(chat_items::id)
        .select(chat_items::body)
        .load::<String>(c)
        .map_err(err)?
        .iter()
        .filter_map(|b| serde_json::from_str(b).ok())
        .collect();
    Ok(Chat { id: id.to_string(), title, items })
}

/// Add a message as the model sees it.
// Spec: counsel.CHT-5
pub fn add_message(c: &mut SqliteConnection, chat_id: &str, body: &Value, model: Option<&str>, now: i64) -> DbResult<()> {
    diesel::insert_into(chat_messages::table)
        .values((
            chat_messages::chat_id.eq(chat_id),
            chat_messages::body.eq(body.to_string()),
            chat_messages::model.eq(model),
            chat_messages::created_at.eq(now),
        ))
        .execute(c)
        .map_err(err)?;
    Ok(())
}

/// The conversation as the model sees it, oldest first.
// Spec: counsel.CHT-1
pub fn messages(c: &mut SqliteConnection, chat_id: &str) -> DbResult<Vec<Value>> {
    Ok(chat_messages::table
        .filter(chat_messages::chat_id.eq(chat_id))
        .order(chat_messages::id)
        .select(chat_messages::body)
        .load::<String>(c)
        .map_err(err)?
        .iter()
        .filter_map(|b| serde_json::from_str(b).ok())
        .collect())
}

/// Add an item the chat shows; returns its row id.
pub fn add_item(c: &mut SqliteConnection, chat_id: &str, item: &ChatItem, now: i64) -> DbResult<i64> {
    let body = serde_json::to_string(item).map_err(err)?;
    diesel::insert_into(chat_items::table)
        .values((chat_items::chat_id.eq(chat_id), chat_items::body.eq(body), chat_items::created_at.eq(now)))
        .execute(c)
        .map_err(err)?;
    last_id(c).map_err(err)
}

pub fn set_item(c: &mut SqliteConnection, item_id: i64, item: &ChatItem) -> DbResult<()> {
    let body = serde_json::to_string(item).map_err(err)?;
    diesel::update(chat_items::table.filter(chat_items::id.eq(item_id as i32))).set(chat_items::body.eq(body)).execute(c).map_err(err)?;
    Ok(())
}

pub fn item(c: &mut SqliteConnection, item_id: i64) -> DbResult<Option<ChatItem>> {
    let body = chat_items::table
        .filter(chat_items::id.eq(item_id as i32))
        .select(chat_items::body)
        .first::<String>(c)
        .optional()
        .map_err(err)?;
    Ok(body.and_then(|b| serde_json::from_str(&b).ok()))
}

pub fn add_change(c: &mut SqliteConnection, chat_id: &str, action: &Value, before: &Value, after: Option<&Value>, state: &str, now: i64) -> DbResult<i64> {
    diesel::insert_into(analyst_changes::table)
        .values((
            analyst_changes::chat_id.eq(chat_id),
            analyst_changes::action.eq(action.to_string()),
            analyst_changes::before.eq(before.to_string()),
            analyst_changes::after.eq(after.map(|a| a.to_string())),
            analyst_changes::state.eq(state),
            analyst_changes::created_at.eq(now),
        ))
        .execute(c)
        .map_err(err)?;
    last_id(c).map_err(err)
}

pub fn change(c: &mut SqliteConnection, id: i64) -> DbResult<ChangeRecord> {
    let (id, chat_id, item_id, action, before, after, state) = analyst_changes::table
        .filter(analyst_changes::id.eq(id as i32))
        .select((
            analyst_changes::id,
            analyst_changes::chat_id,
            analyst_changes::item_id,
            analyst_changes::action,
            analyst_changes::before,
            analyst_changes::after,
            analyst_changes::state,
        ))
        .first::<(i32, String, Option<i64>, String, String, Option<String>, String)>(c)
        .optional()
        .map_err(err)?
        .ok_or("There is no such change.")?;
    let parse = |s: &str| serde_json::from_str::<Value>(s).map_err(err);
    Ok(ChangeRecord {
        id: id.into(),
        chat_id,
        item_id,
        action: parse(&action)?,
        before: parse(&before)?,
        after: after.as_deref().map(parse).transpose()?,
        state,
    })
}

pub fn update_change(c: &mut SqliteConnection, id: i64, item_id: Option<i64>, after: Option<&Value>, state: &str) -> DbResult<()> {
    let row = analyst_changes::table.filter(analyst_changes::id.eq(id as i32));
    diesel::update(row)
        .set((analyst_changes::state.eq(state), analyst_changes::after.eq(after.map(|a| a.to_string()))))
        .execute(c)
        .map_err(err)?;
    if let Some(item_id) = item_id {
        diesel::update(row).set(analyst_changes::item_id.eq(item_id)).execute(c).map_err(err)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Spec: counsel.CHT-3, counsel.CHT-4, counsel.CHT-5
    #[test]
    fn chats_keep_everything_and_list_newest_first() {
        let mut c = crate::db::open_in_memory().unwrap();
        create(&mut c, "a", 10).unwrap();
        create(&mut c, "b", 20).unwrap();
        add_message(&mut c, "a", &json!({"role": "user", "content": "hej"}), None, 11).unwrap();
        add_message(&mut c, "a", &json!({"role": "assistant", "content": "Hej!"}), Some("openai/gpt-5"), 12).unwrap();
        add_item(&mut c, "a", &ChatItem::User { text: "hej".into() }, 11).unwrap();
        let i = add_item(&mut c, "a", &ChatItem::Assistant { text: "Hej!".into(), model: "openai/gpt-5".into(), stopped: false }, 12).unwrap();
        touch(&mut c, "a", 30).unwrap();
        let ids: Vec<_> = list(&mut c).unwrap().into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["a", "b"]);
        assert_eq!(messages(&mut c, "a").unwrap().len(), 2);
        assert!(messages(&mut c, "b").unwrap().is_empty(), "a chat sees only its own messages");
        let chat = load(&mut c, "a").unwrap();
        assert_eq!(chat.items.len(), 2);
        assert!(matches!(item(&mut c, i).unwrap(), Some(ChatItem::Assistant { .. })));
        rename(&mut c, "a", "  Lager 2023 ").unwrap();
        assert_eq!(title(&mut c, "a").unwrap().as_deref(), Some("Lager 2023"));
        let ch = add_change(&mut c, "a", &json!({"action": "x"}), &json!(1), Some(&json!(2)), "done", 13).unwrap();
        update_change(&mut c, ch, Some(i), Some(&json!(2)), "undone").unwrap();
        assert_eq!(change(&mut c, ch).unwrap().state, "undone");
        delete(&mut c, "a").unwrap();
        assert!(load(&mut c, "a").is_err());
        assert!(change(&mut c, ch).is_err());
        assert!(messages(&mut c, "a").unwrap().is_empty());
    }

    #[test]
    fn items_serialize_as_the_interface_expects() {
        let q = ChatItem::Query { sql: "SELECT 1".into(), row_count: 1, columns: vec!["1".into()], rows: vec![vec![json!(1)]], truncated: false, error: None };
        let v = serde_json::to_value(&q).unwrap();
        assert_eq!(v["kind"], "query");
        assert_eq!(v["rowCount"], 1);
        let e = serde_json::to_value(ChatItem::Error { error_kind: ErrorKind::RateLimit, message: "m".into() }).unwrap();
        assert_eq!((e["kind"].as_str(), e["errorKind"].as_str()), (Some("error"), Some("rateLimit")));
        let p = serde_json::to_value(ChatItem::Proposal { id: 1, summary: "s".into(), lost: "l".into(), state: ProposalState::Proposed }).unwrap();
        assert_eq!(p["state"], "proposed");
    }
}

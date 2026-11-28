//! The analyst: Wallstreet's agent, made after the shared part Counsel. It runs on
//! the model the user chose on OpenRouter, with the user's own key, called directly
//! from the app. It reads the ledger with SQL that can't write (`sqlread`), reads
//! the computed report, and changes the app only through `actions`, the same code
//! the screens use: what adds applies at once with an undo, what overwrites is
//! proposed and waits for the user. Each conversation is a chat of its own
//! (`chats`), kept as it happens.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::actions::{Action, Effect};
use crate::chats::{self, ChangeState, ChatItem, ErrorKind, ProposalState};
use crate::settings::Provider;
use crate::{accounts, analysis, ledger, sqlread, AppState};

/// The most rows one query returns (spec value `counsel.query-rows`).
pub const QUERY_ROWS: usize = 500;
/// How long one query may run (spec value `counsel.query-timeout`).
pub const QUERY_TIMEOUT_MS: u64 = 5_000;
/// How many tool calls one answer may make (spec value `counsel.max-steps`).
pub const MAX_STEPS: usize = 20;

/// The agent's profession and what the app is for: Wallstreet's values for
/// `counsel.profession` and `counsel.purpose` (in the import, `.spec/index.json`).
pub const PROFESSION: &str = "analyst";
pub const PURPOSE: &str = "Shows which Danish tax regime each krone of return on the user's Nordnet investments falls under, and helps keep the ledger, prices and accounts complete.";

const CHAT_URL: &str = "https://openrouter.ai/api/v1/chat/completions";
const MODELS_URL: &str = "https://openrouter.ai/api/v1/models?supported_parameters=tools";
const KEY_URL: &str = "https://openrouter.ai/api/v1/key";
const ANTHROPIC_MODELS_URL: &str = "https://api.anthropic.com/v1/models";

/// What the user has open, and their clock, sent with each message.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendContext {
    pub path: String,
    pub item: Option<String>,
    pub time_zone: String,
    pub now: String,
}

/// What the chat is told while an answer is made.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AnalystEvent {
    Chat { id: String },
    Text { delta: String },
    Item { item: ChatItem },
    Changed {},
    Title { title: String },
    Done {},
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoResult {
    pub undone: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyCheck {
    pub accepted: bool,
    pub reason: Option<String>,
    pub credit_remaining: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub context_length: Option<i64>,
    pub prompt_per_million: Option<f64>,
    pub completion_per_million: Option<f64>,
}

/// A running answer, so it can be stopped.
#[derive(Default)]
pub struct Stop {
    flag: AtomicBool,
    notify: tokio::sync::Notify,
}

impl Stop {
    fn stop(&self) {
        self.flag.store(true, Ordering::SeqCst);
        // Keeps a permit if nothing is waiting yet, so a stop is never missed.
        self.notify.notify_one();
    }

    fn stopped(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

/// The answers being made, by chat.
#[derive(Default)]
pub struct Runtime {
    running: Mutex<HashMap<String, Arc<Stop>>>,
}

impl Runtime {
    fn start(&self, chat: &str) -> Arc<Stop> {
        let stop = Arc::new(Stop::default());
        if let Ok(mut m) = self.running.lock() {
            m.insert(chat.to_string(), stop.clone());
        }
        stop
    }

    fn finish(&self, chat: &str, stop: &Arc<Stop>) {
        if let Ok(mut m) = self.running.lock()
            && m.get(chat).is_some_and(|s| Arc::ptr_eq(s, stop))
        {
            m.remove(chat);
        }
    }

    // Spec: counsel.AGT-2
    pub fn stop(&self, chat: &str) {
        if let Some(s) = self.running.lock().ok().and_then(|m| m.get(chat).cloned()) {
            s.stop();
        }
    }
}

type Emit<'a> = &'a (dyn Fn(AnalystEvent) + Send + Sync);

fn now() -> i64 {
    ledger::now_unix() as i64
}

fn with_db<T>(state: &AppState, f: impl FnOnce(&mut diesel::sqlite::SqliteConnection) -> Result<T, String>) -> Result<T, String> {
    let mut c = state.db.lock().map_err(|e| e.to_string())?;
    f(&mut c)
}

fn http() -> Result<reqwest::Client, String> {
    reqwest::Client::builder().connect_timeout(Duration::from_secs(20)).build().map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Instructions and tools
// ---------------------------------------------------------------------------

/// The agent's instructions.
// Spec: counsel.IDN-1, counsel.IDN-2, counsel.IDN-3, counsel.IDN-4, counsel.ACT-4, counsel.DAT-5, ANL-6, ANL-7
pub fn system_prompt(model: &str, ctx: &SendContext) -> String {
    let tables: String = sqlread::TABLES.iter().map(|(name, about, _)| format!("- {name}: {about}\n")).collect();
    format!(
        "You are the user's {PROFESSION} in Wallstreet, an app on their own device. What the app is for: {PURPOSE}\n\n\
You are an AI, running on the model {model} through OpenRouter. Introduce yourself as \"your {PROFESSION}\", never by a personal name, and never claim to be a person; if asked, say you are an AI and which model you run on. Answer in the language the user writes in.\n\n\
The data: the user's Nordnet transactions (one export row per transaction) in depots; each depot has a type (frit depot, aktiesparekonto or a pension account) and depots form accounts. Every instrument is classified as realisation (realisationsbeskatning), lagerAktie (lagerbeskatning, aktieindkomst: on SKAT's positivliste) or lagerKapital (lagerbeskatning, kapitalindkomst); in an aktiesparekonto or pension account everything is lager. The app splits each year's return into lager, realised gains, dividends and unrealised change, using year-end prices (typed by the user, read from statements, or fetched as market prices).\n\n\
Units: amounts are whole øre (100 øre = 1 krone) and quantities whole millionths of a unit (1000000 = one unit); prices are øre per whole unit; exchange rates are millionths of a krone per unit of the currency. Always give amounts to the user in kroner and quantities in units.\n\n\
The app shows which tax regime each amount falls under; it computes no tax, and neither do you: no tax amounts, rates or thresholds.\n\n\
Tools: list_tables describes the tables you can read with query (one SELECT at a time, at most {QUERY_ROWS} rows). report gives an account's computed figures per year and per holding, which aren't stored in the database; accounts lists the accounts. The other tools change the app: use them only when the user asked for that change. A change you think of yourself, propose in words and wait for the user. Removing or replacing something that is set is put to the user to confirm; you'll be told what they decided. open shows the user a place in the app. name_chat names the chat: once its topic is clear, in your first answer, give it a name of at most six words in the user's language; a chat that already has a name keeps it. When data is missing (a price, a rate, a cost), say so plainly and what would fill it.\n\n\
Readable tables:\n{tables}\n\
Now: {} ({}).",
        ctx.now, ctx.time_zone
    )
}

fn fun(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": { "type": "object", "properties": properties, "required": required, "additionalProperties": false }
        }
    })
}

fn nullable(t: &str, description: &str) -> Value {
    json!({ "type": [t, "null"], "description": description })
}

/// The tools the analyst has.
// Spec: counsel.DAT-1, counsel.DAT-4, counsel.DAT-7, counsel.ACT-1, counsel.ACT-9, counsel.CHT-9, ANL-2, ANL-3
pub fn tools() -> Value {
    let isin = json!({ "type": "string", "description": "The instrument's ISIN." });
    let year = json!({ "type": "integer", "description": "The year." });
    json!([
        fun("list_tables", "The tables you can read, with their columns, types and what they hold.", json!({}), &[]),
        fun("query", "Run one SQL SELECT on the app's database (read-only). Returns at most 500 rows.", json!({ "sql": { "type": "string" } }), &["sql"]),
        fun("accounts", "The accounts (a frit depot account and each other depot) with their ids and depots.", json!({}), &[]),
        fun(
            "report",
            "An account's computed figures: per year the growth split into lager (aktie/kapital), realised gains, dividends and unrealised change, with the holdings whose figure is missing; per holding its classification, cost, prices and warnings. Amounts in øre.",
            json!({ "account": { "type": "string", "description": "The account id from accounts." }, "year": nullable("integer", "Only this year; null for every year.") }),
            &["account", "year"],
        ),
        fun("set_price", "Set (or with null remove) the year-end price of an instrument, in øre per whole unit.", json!({ "isin": isin, "year": year, "price": nullable("integer", "Øre per whole unit, or null to remove.") }), &["isin", "year", "price"]),
        fun(
            "set_classification",
            "Set (or with null remove) the tax classification of an instrument by hand, overriding the positivliste.",
            json!({ "isin": isin, "classification": { "type": ["string", "null"], "enum": ["realisation", "lagerAktie", "lagerKapital", null] } }),
            &["isin", "classification"],
        ),
        fun("set_symbol", "Set (or with null remove) the Yahoo Finance symbol used for an instrument's market prices; its fetched prices are dropped.", json!({ "isin": isin, "symbol": nullable("string", "E.g. EUNL.DE, or null.") }), &["isin", "symbol"]),
        fun(
            "set_depot_kind",
            "Set the type of a Nordnet depot.",
            json!({ "depot": { "type": "string" }, "kind": { "type": "string", "enum": ["frit", "aktiesparekonto", "ratepension", "livrente", "aldersopsparing", "excluded"] } }),
            &["depot", "kind"],
        ),
        fun("set_depot_label", "Name a depot (or with null remove its name).", json!({ "depot": { "type": "string" }, "label": nullable("string", "The name, or null.") }), &["depot", "label"]),
        fun(
            "set_fx_rate",
            "Set (or with null remove) an exchange rate for a currency and year, in millionths of a krone per unit of the currency.",
            json!({ "currency": { "type": "string" }, "year": year, "rate": nullable("integer", "E.g. 7460000 for 7.46 DKK, or null.") }),
            &["currency", "year", "rate"],
        ),
        fun("set_transfer_cost", "Set (or with null remove) the acquisition cost, in øre, of a transfer in that has none.", json!({ "key": { "type": "string", "description": "The transaction's key." }, "cost": nullable("integer", "Øre, or null.") }), &["key", "cost"]),
        fun("update_market_prices", "Fetch symbols and year-end prices from Yahoo Finance for every held instrument.", json!({}), &[]),
        fun("fetch_fx_rates", "Fetch the ECB reference rates the ledger needs.", json!({}), &[]),
        fun(
            "name_chat",
            "Name this chat: at most six words saying what it is about, in the user's language. Only a chat still named by its first message can be named.",
            json!({ "title": { "type": "string" } }),
            &["title"],
        ),
        fun(
            "open",
            "Open a place in the app for the user: /overview, /holdings, /holdings/<ISIN>, /ledger, /data, /settings/statements or /settings/analyst.",
            json!({ "path": { "type": "string" } }),
            &["path"],
        ),
    ])
}

/// A place the analyst may open.
// Spec: counsel.ACT-9, UI-7
pub fn valid_path(path: &str) -> bool {
    const PLACES: &[&str] = &["/overview", "/holdings", "/ledger", "/data", "/settings/statements", "/settings/analyst"];
    PLACES.contains(&path)
        || path
            .strip_prefix("/holdings/")
            .is_some_and(|isin| isin.len() == 12 && isin.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
}

/// The user's message as the model gets it: with what they have open.
// Spec: counsel.DAT-8
pub fn user_message(text: &str, ctx: &SendContext) -> Value {
    let open = match &ctx.item {
        Some(item) => format!("{} (item: {item})", ctx.path),
        None => ctx.path.clone(),
    };
    json!({ "role": "user", "content": format!("{text}\n\n[The user has open in the app: {open}]") })
}

// ---------------------------------------------------------------------------
// The stream
// ---------------------------------------------------------------------------

/// Splits a server-sent-events body into the JSON of each `data:` line.
#[derive(Default)]
pub struct Sse {
    buf: String,
}

impl Sse {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Value> {
        self.buf.push_str(&String::from_utf8_lossy(bytes));
        let mut out = Vec::new();
        while let Some(i) = self.buf.find('\n') {
            let line: String = self.buf.drain(..=i).collect();
            let line = line.trim();
            if let Some(data) = line.strip_prefix("data:") {
                let data = data.trim();
                if data != "[DONE]"
                    && let Ok(v) = serde_json::from_str(data)
                {
                    out.push(v);
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// One answer from the model, put together from its stream.
#[derive(Debug, Default)]
pub struct Turn {
    pub text: String,
    pub calls: Vec<Call>,
    pub finish: Option<String>,
    pub error: Option<(Option<u16>, String)>,
}

impl Turn {
    /// Take one chunk; returns the text it added.
    pub fn apply(&mut self, v: &Value) -> Option<String> {
        if let Some(msg) = v["error"]["message"].as_str() {
            let code = v["error"]["code"].as_u64().and_then(|c| u16::try_from(c).ok());
            self.error = Some((code, msg.to_string()));
            return None;
        }
        let choice = &v["choices"][0];
        if let Some(f) = choice["finish_reason"].as_str() {
            self.finish = Some(f.to_string());
            if f == "error" {
                let msg = choice["error"]["message"].as_str().unwrap_or("the provider returned an error");
                self.error = Some((None, msg.to_string()));
            }
        }
        let delta = &choice["delta"];
        for tc in delta["tool_calls"].as_array().into_iter().flatten() {
            let i = tc["index"].as_u64().unwrap_or(self.calls.len() as u64) as usize;
            while self.calls.len() <= i {
                self.calls.push(Call::default());
            }
            let call = &mut self.calls[i];
            if let Some(id) = tc["id"].as_str() {
                call.id = id.to_string();
            }
            if let Some(name) = tc["function"]["name"].as_str() {
                call.name.push_str(name);
            }
            if let Some(args) = tc["function"]["arguments"].as_str() {
                call.arguments.push_str(args);
            }
        }
        match delta["content"].as_str() {
            Some(t) if !t.is_empty() => {
                self.text.push_str(t);
                Some(t.to_string())
            }
            _ => None,
        }
    }

    /// The answer as a message in the conversation.
    pub fn message(&self) -> Value {
        let mut m = json!({ "role": "assistant", "content": if self.text.is_empty() { Value::Null } else { Value::from(self.text.clone()) } });
        if !self.calls.is_empty() {
            m["tool_calls"] = self
                .calls
                .iter()
                .map(|c| json!({ "id": c.id, "type": "function", "function": { "name": c.name, "arguments": if c.arguments.is_empty() { "{}" } else { &c.arguments } } }))
                .collect();
        }
        m
    }
}

/// A failed request in plain words, and what to do about it.
// Spec: counsel.AGT-4, counsel.CHT-6
pub fn classify(status: Option<u16>, message: &str, model: &str) -> (ErrorKind, String) {
    let m = message.to_lowercase();
    let too_long = m.contains("context length") || m.contains("context_length") || m.contains("maximum context") || m.contains("too many tokens") || m.contains("prompt is too long");
    let no_model = m.contains("not a valid model") || m.contains("no endpoints") || m.contains("model not found") || (m.contains("model") && (m.contains("not found") || m.contains("not available") || m.contains("does not exist")));
    match status {
        None if message.is_empty() => (ErrorKind::Network, "OpenRouter can't be reached. Check the network connection and try again.".into()),
        Some(401) => (ErrorKind::Key, "OpenRouter didn't accept the API key. Replace it under Settings → Analyst.".into()),
        Some(402) => (ErrorKind::Credit, "The OpenRouter account has run out of credit. Add credit at openrouter.ai, then try again.".into()),
        Some(429) => (ErrorKind::RateLimit, "OpenRouter is limiting requests right now. Wait a minute and try again.".into()),
        _ if too_long => (ErrorKind::TooLong, format!("This chat has grown too long for {model}. Start a new chat to go on.")),
        Some(404) => (ErrorKind::Model, format!("OpenRouter no longer offers {model}. Choose another model under Settings → Analyst.")),
        _ if no_model => (ErrorKind::Model, format!("OpenRouter no longer offers {model}. Choose another model under Settings → Analyst.")),
        Some(s) => (ErrorKind::Other, format!("OpenRouter answered {s}: {message}")),
        None => (ErrorKind::Other, format!("OpenRouter: {message}")),
    }
}

fn error_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(String::from))
        .unwrap_or_else(|| body.chars().take(300).collect())
}

/// Stream one answer. Returns the turn so far and whether it was stopped.
async fn stream(http: &reqwest::Client, key: &str, body: &Value, stop: &Stop, emit: Emit<'_>) -> (Turn, bool) {
    let mut turn = Turn::default();
    let resp = tokio::select! {
        r = http.post(CHAT_URL).bearer_auth(key).header("X-Title", "Wallstreet").header("Content-Type", "application/json").body(body.to_string()).send() => r,
        _ = stop.notify.notified() => return (turn, true),
    };
    let mut resp = match resp {
        Ok(r) => r,
        Err(_) => {
            turn.error = Some((None, String::new()));
            return (turn, false);
        }
    };
    let status = resp.status().as_u16();
    if status != 200 {
        let text = resp.text().await.unwrap_or_default();
        turn.error = Some((Some(status), error_message(&text)));
        return (turn, false);
    }
    let mut sse = Sse::default();
    loop {
        let chunk = tokio::select! {
            c = resp.chunk() => c,
            _ = stop.notify.notified() => return (turn, true),
        };
        match chunk {
            Ok(Some(bytes)) => {
                for v in sse.push(&bytes) {
                    if let Some(delta) = turn.apply(&v) {
                        emit(AnalystEvent::Text { delta });
                    }
                }
            }
            Ok(None) => break,
            Err(_) => {
                turn.error = Some((None, String::new()));
                break;
            }
        }
    }
    (turn, stop.stopped())
}

// ---------------------------------------------------------------------------
// Answering
// ---------------------------------------------------------------------------

fn item(state: &AppState, chat: &str, item: ChatItem, emit: Emit<'_>) -> Result<String, String> {
    let id = with_db(state, |c| chats::add_item(c, chat, &item, now()))?;
    emit(AnalystEvent::Item { item });
    Ok(id)
}

fn message(state: &AppState, chat: &str, body: &Value, model: Option<&str>) -> Result<(), String> {
    with_db(state, |c| chats::add_message(c, chat, body, model, now()))
}

/// Answer a message in a chat (a new one with `chat_id: None`). Everything is kept
/// as it happens; the result is the chat's id.
// Spec: counsel.AGT-1, counsel.AGT-2, counsel.AGT-3, counsel.CHT-1, counsel.CHT-2, counsel.CHT-5, counsel.SET-5
pub(crate) async fn send(state: &AppState, chat_id: Option<String>, text: String, ctx: SendContext, emit: Emit<'_>) -> Result<String, String> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("Write a message first.".into());
    }
    let settings = state.settings.lock().map_err(|e| e.to_string())?.clone();
    let key = settings.api_key(Provider::OpenRouter).ok_or("Add an OpenRouter API key under Settings → Analyst first.")?;
    let model = settings.analyst_model.clone().ok_or("Choose a model under Settings → Analyst first.")?;
    if settings.analyst_model_missing {
        return Err(format!("OpenRouter no longer offers {model}. Choose another model under Settings → Analyst."));
    }

    let (chat, first_title) = match chat_id {
        Some(id) if with_db(state, |c| chats::exists(c, &id))? => (id, None),
        Some(_) => return Err("There is no such chat.".into()),
        None => {
            let id = chats::new_id();
            with_db(state, |c| chats::create(c, &id, now()))?;
            // Spec: counsel.CHT-9
            // Named by its first message until the analyst names it (name_chat).
            let title = first_message_title(&text);
            with_db(state, |c| chats::rename(c, &id, &title))?;
            (id, Some(title))
        }
    };
    emit(AnalystEvent::Chat { id: chat.clone() });
    if let Some(title) = first_title {
        emit(AnalystEvent::Title { title });
    }
    message(state, &chat, &user_message(&text, &ctx), None)?;
    item(state, &chat, ChatItem::User { text: text.clone() }, emit)?;
    with_db(state, |c| chats::touch(c, &chat, now()))?;

    let stop = state.analyst.start(&chat);
    let result = answer(state, &chat, &key, &model, &ctx, &stop, emit).await;
    state.analyst.finish(&chat, &stop);
    with_db(state, |c| chats::touch(c, &chat, now()))?;
    result?;
    emit(AnalystEvent::Done {});
    Ok(chat)
}

/// Run the model and its tool calls until it answers, is stopped or fails.
/// Returns whether it gave a complete answer.
async fn answer(state: &AppState, chat: &str, key: &str, model: &str, ctx: &SendContext, stop: &Stop, emit: Emit<'_>) -> Result<bool, String> {
    let http = http()?;
    let system = json!({ "role": "system", "content": system_prompt(model, ctx) });
    let mut calls_made = 0usize;
    loop {
        if stop.stopped() {
            return Ok(false);
        }
        let mut messages = vec![system.clone()];
        messages.extend(with_db(state, |c| chats::messages(c, chat))?);
        let mut body = json!({ "model": model, "messages": messages, "stream": true, "tools": tools() });
        // Spec: counsel.AGT-3
        if calls_made >= MAX_STEPS {
            body["tool_choice"] = json!("none");
        }
        let (turn, stopped) = stream(&http, key, &body, stop, emit).await;

        if let Some((status, msg)) = &turn.error {
            if !turn.text.is_empty() {
                message(state, chat, &json!({ "role": "assistant", "content": turn.text }), Some(model))?;
                item(state, chat, ChatItem::Assistant { text: turn.text.clone(), model: model.into(), stopped: false }, emit)?;
            }
            let (error_kind, message_) = classify(*status, msg, model);
            if error_kind == ErrorKind::Model {
                state.update_settings(|s| s.analyst_model_missing = true)?;
            }
            item(state, chat, ChatItem::Error { error_kind, message: message_ }, emit)?;
            return Ok(false);
        }
        if stopped {
            // What was written so far stays, without the calls it hadn't finished.
            if !turn.text.is_empty() {
                message(state, chat, &json!({ "role": "assistant", "content": turn.text }), Some(model))?;
                item(state, chat, ChatItem::Assistant { text: turn.text.clone(), model: model.into(), stopped: true }, emit)?;
            }
            return Ok(false);
        }

        message(state, chat, &turn.message(), Some(model))?;
        if !turn.text.is_empty() {
            item(state, chat, ChatItem::Assistant { text: turn.text.clone(), model: model.into(), stopped: false }, emit)?;
        }
        if turn.calls.is_empty() {
            return Ok(true);
        }
        for call in &turn.calls {
            let result = if stop.stopped() {
                "Stopped by the user before this ran.".to_string()
            } else if calls_made >= MAX_STEPS {
                format!("Not run: the limit of {MAX_STEPS} tool calls for one answer is reached. Answer with what you found.")
            } else {
                calls_made += 1;
                run_tool(state, chat, call, emit).await
            };
            message(state, chat, &json!({ "role": "tool", "tool_call_id": call.id, "content": result }), None)?;
        }
    }
}

/// The name a chat has until the analyst names it: the first message, on one
/// line, cut at a word to at most 60 characters.
fn first_message_title(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= 60 {
        return if line.is_empty() { "Untitled chat".into() } else { line };
    }
    let cut: String = line.chars().take(60).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head).trim_end_matches([',', '.', ';', ':']);
    format!("{cut}…")
}

/// A title that names nothing: empty, or a lone label such as `User:` (what an
/// earlier way of naming chats could produce).
fn is_label_only(title: &str) -> bool {
    let t = title.trim();
    t.is_empty() || (t.ends_with(':') && !t.trim_end_matches(':').contains(' '))
}

/// Name a chat for the analyst. Only a chat still named by its first message (or
/// not really named) can be: a name the user or the analyst gave it stays.
// Spec: counsel.CHT-9
fn name_chat(state: &AppState, chat: &str, title: &str, emit: Emit<'_>) -> Result<String, String> {
    let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches(['"', '\'', '.', '*']).chars().take(80).collect();
    if title.is_empty() {
        return Err("Give the chat a name.".into());
    }
    let current = with_db(state, |c| chats::title(c, chat))?;
    let first = with_db(state, |c| chats::load(c, chat))?.items.into_iter().find_map(|i| match i {
        ChatItem::User { text } => Some(first_message_title(&text)),
        _ => None,
    });
    let unnamed = match &current {
        None => true,
        Some(t) => is_label_only(t) || Some(t) == first.as_ref(),
    };
    if !unnamed {
        return Err(format!("The chat is named \"{}\" already; that name stays.", current.unwrap_or_default()));
    }
    with_db(state, |c| chats::rename(c, chat, &title))?;
    emit(AnalystEvent::Title { title: title.clone() });
    Ok(format!("The chat is now named \"{title}\"."))
}

// ---------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------

fn action_from(name: &str, args: &Value) -> Option<Result<Action, String>> {
    let tag = match name {
        "set_price" => "setPrice",
        "set_classification" => "setClassification",
        "set_symbol" => "setSymbol",
        "set_depot_kind" => "setDepotKind",
        "set_depot_label" => "setDepotLabel",
        "set_fx_rate" => "setFxRate",
        "set_transfer_cost" => "setTransferCost",
        "update_market_prices" => "updateMarketPrices",
        "fetch_fx_rates" => "fetchFxRates",
        _ => return None,
    };
    let mut v = if args.is_object() { args.clone() } else { json!({}) };
    v["action"] = json!(tag);
    Some(serde_json::from_value::<Action>(v).map_err(|e| format!("The arguments don't fit: {e}")).and_then(Action::normalized))
}

async fn run_tool(state: &AppState, chat: &str, call: &Call, emit: Emit<'_>) -> String {
    let args: Value = if call.arguments.trim().is_empty() {
        json!({})
    } else {
        match serde_json::from_str(&call.arguments) {
            Ok(v) => v,
            Err(e) => return format!("The arguments aren't valid JSON: {e}"),
        }
    };
    let out = match call.name.as_str() {
        // Spec: counsel.DAT-4
        "list_tables" => sqlread::list_tables(&state.db_path).map(|t| json!(t).to_string()),
        "query" => query(state, chat, args["sql"].as_str().unwrap_or(""), emit).await,
        "accounts" => state.ledger.lock().map_err(|e| e.to_string()).map(|l| json!(accounts::accounts(&l)).to_string()),
        "report" => report(state, args["account"].as_str().unwrap_or(""), args["year"].as_i64()),
        "name_chat" => name_chat(state, chat, args["title"].as_str().unwrap_or(""), emit),
        // Spec: counsel.ACT-9
        "open" => {
            let path = args["path"].as_str().unwrap_or("").trim().to_string();
            if valid_path(&path) {
                item(state, chat, ChatItem::Open { path: path.clone() }, emit).map(|_| format!("Opened {path} for the user."))
            } else {
                Err(format!("{path} isn't a place in the app."))
            }
        }
        name => match action_from(name, &args) {
            Some(Ok(action)) => act(state, chat, action, emit).await,
            Some(Err(e)) => Err(e),
            None => Err(format!("There is no tool called {name}.")),
        },
    };
    out.unwrap_or_else(|e| format!("Failed: {e}"))
}

/// Run a query and show it in the chat.
// Spec: counsel.DAT-2, counsel.DAT-3, counsel.DAT-9
async fn query(state: &AppState, chat: &str, sql: &str, emit: Emit<'_>) -> Result<String, String> {
    let path = state.db_path.clone();
    let owned = sql.to_string();
    let result = tokio::task::spawn_blocking(move || sqlread::query(&path, &owned, QUERY_ROWS, Duration::from_millis(QUERY_TIMEOUT_MS)))
        .await
        .map_err(|e| e.to_string())?;
    let shown = match &result {
        Ok(r) => ChatItem::Query { sql: sql.into(), row_count: r.rows.len(), columns: r.columns.clone(), rows: r.rows.clone(), truncated: r.truncated, error: None },
        Err(e) => ChatItem::Query { sql: sql.into(), row_count: 0, columns: vec![], rows: vec![], truncated: false, error: Some(e.clone()) },
    };
    item(state, chat, shown, emit)?;
    let r = result?;
    Ok(json!({ "columns": r.columns, "rows": r.rows, "rowCount": r.rows.len(), "truncated": r.truncated, "note": r.note }).to_string())
}

// Spec: ANL-2
fn report(state: &AppState, account: &str, year: Option<i64>) -> Result<String, String> {
    let l = state.ledger.lock().map_err(|e| e.to_string())?;
    let acc = accounts::find(&l, account).ok_or_else(|| format!("There is no account '{account}'; see accounts."))?;
    let mut v = serde_json::to_value(analysis::build_report(&l, &acc)).map_err(|e| e.to_string())?;
    if let Some(y) = year {
        let keep = |a: &mut Value| {
            if let Some(list) = a.as_array_mut() {
                list.retain(|x| x["year"].as_i64() == Some(y));
            }
        };
        keep(&mut v["years"]);
        for i in v["instruments"].as_array_mut().into_iter().flatten() {
            keep(&mut i["years"]);
        }
    }
    Ok(v.to_string())
}

/// Make a change the user asked for: at once with an undo if it only adds, or as a
/// proposal if it would overwrite or remove something.
// Spec: counsel.ACT-1, counsel.ACT-2, counsel.ACT-5, counsel.ACT-6, counsel.ACT-8, ANL-4
async fn act(state: &AppState, chat: &str, action: Action, emit: Emit<'_>) -> Result<String, String> {
    let (effect, summary, path, before) = {
        let l = state.ledger.lock().map_err(|e| e.to_string())?;
        (action.effect(&l), action.summary(&l), action.path(&l), action.snapshot(&l))
    };
    let action_json = serde_json::to_value(&action).map_err(|e| e.to_string())?;
    match effect {
        Effect::None => Ok("Nothing to change: it is so already.".into()),
        Effect::Overwrites { lost } => {
            let id = with_db(state, |c| chats::add_change(c, chat, &action_json, &before, None, "proposed", now()))?;
            let item_id = item(state, chat, ChatItem::Proposal { id: id.clone(), summary: summary.clone(), lost: lost.clone(), state: ProposalState::Proposed }, emit)?;
            with_db(state, |c| chats::update_change(c, &id, Some(&item_id), None, "proposed"))?;
            Ok(format!("Proposed to the user, as it would replace or remove {lost}: \"{summary}\". It happens only once they confirm; you'll be told."))
        }
        Effect::Adds => {
            let (before, after, detail) = if action.fetches() {
                let detail = match action {
                    Action::UpdateMarketPrices => crate::market_update(state).await.map(|u| json!(u).to_string())?,
                    _ => crate::ensure_rates(state, Default::default()).await.map(|f| json!(f).to_string())?,
                };
                let l = state.ledger.lock().map_err(|e| e.to_string())?;
                (before, action.snapshot(&l), detail)
            } else {
                let (b, a) = state.update(action.tables(), |l| {
                    let b = action.snapshot(l);
                    action.apply(l)?;
                    Ok((b, action.snapshot(l)))
                })?;
                (b, a, String::new())
            };
            let id = with_db(state, |c| chats::add_change(c, chat, &action_json, &before, Some(&after), "done", now()))?;
            let item_id = item(state, chat, ChatItem::Change { id: id.clone(), summary: summary.clone(), path, state: ChangeState::Done }, emit)?;
            with_db(state, |c| chats::update_change(c, &id, Some(&item_id), Some(&after), "done"))?;
            emit(AnalystEvent::Changed {});
            Ok(format!("Done: {summary}. The user can undo it.{}", if detail.is_empty() { String::new() } else { format!(" Result: {detail}") }))
        }
    }
}

/// Undo a change, unless what it changed has changed since.
// Spec: counsel.ACT-7
pub(crate) fn undo(state: &AppState, change_id: &str) -> Result<UndoResult, String> {
    let rec = with_db(state, |c| chats::change(c, change_id))?;
    if rec.state != "done" {
        return Ok(UndoResult { undone: false, reason: Some("This change isn't one that can be undone now.".into()) });
    }
    let action: Action = serde_json::from_value(rec.action.clone()).map_err(|e| e.to_string())?;
    let after = rec.after.clone().unwrap_or(Value::Null);
    let undone = state.update(action.tables(), |l| {
        if action.snapshot(l) != after {
            return Ok(false);
        }
        action.restore(l, &rec.before)?;
        Ok(true)
    })?;
    if !undone {
        return Ok(UndoResult { undone: false, reason: Some("It has changed since, so undoing it would lose that; nothing was changed.".into()) });
    }
    with_db(state, |c| {
        chats::update_change(c, change_id, None, rec.after.as_ref(), "undone")?;
        let mut summary = String::new();
        if let Some(item_id) = rec.item_id.as_deref()
            && let Some(ChatItem::Change { id, summary: s, path, .. }) = chats::item(c, item_id)?
        {
            summary = s.clone();
            chats::set_item(c, item_id, &ChatItem::Change { id, summary: s, path, state: ChangeState::Undone })?;
        }
        chats::add_message(c, &rec.chat_id, &json!({ "role": "user", "content": format!("[A note from the app: the user undid \"{summary}\".]") }), None, now())
    })?;
    Ok(UndoResult { undone: true, reason: None })
}

/// Confirm or decline a proposal. The analyst is told either way.
// Spec: counsel.ACT-6, ANL-4
pub(crate) fn confirm(state: &AppState, change_id: &str, accept: bool) -> Result<(), String> {
    let rec = with_db(state, |c| chats::change(c, change_id))?;
    if rec.state != "proposed" {
        return Err("This proposal has been decided already.".into());
    }
    let action: Action = serde_json::from_value(rec.action.clone()).map_err(|e| e.to_string())?;
    let after = if accept {
        Some(state.update(action.tables(), |l| {
            if action.snapshot(l) != rec.before {
                return Err("What it would replace has changed since it was proposed; ask again.".into());
            }
            action.apply(l)?;
            Ok(action.snapshot(l))
        })?)
    } else {
        None
    };
    let (state_text, new_state) = if accept { ("confirmed", ProposalState::Confirmed) } else { ("declined", ProposalState::Declined) };
    with_db(state, |c| {
        chats::update_change(c, change_id, None, after.as_ref(), state_text)?;
        let mut summary = String::new();
        if let Some(item_id) = rec.item_id.as_deref()
            && let Some(ChatItem::Proposal { id, summary: s, lost, .. }) = chats::item(c, item_id)?
        {
            summary = s.clone();
            chats::set_item(c, item_id, &ChatItem::Proposal { id, summary: s, lost, state: new_state })?;
        }
        let note = if accept {
            format!("[A note from the app: the user confirmed \"{summary}\"; it is done.]")
        } else {
            format!("[A note from the app: the user declined \"{summary}\"; nothing was changed.]")
        };
        chats::add_message(c, &rec.chat_id, &json!({ "role": "user", "content": note }), None, now())
    })
}

// ---------------------------------------------------------------------------
// Settings: models and keys
// ---------------------------------------------------------------------------

fn per_million(v: &Value) -> Option<f64> {
    let per_token = match v {
        Value::String(s) => s.parse::<f64>().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }?;
    (per_token >= 0.0).then_some(per_token * 1_000_000.0)
}

/// OpenRouter's models that can call tools.
// Spec: counsel.SET-3
pub fn parse_models(body: &str) -> Result<Vec<ModelInfo>, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("OpenRouter's list of models couldn't be read: {e}"))?;
    let mut out: Vec<ModelInfo> = v["data"]
        .as_array()
        .ok_or("OpenRouter's list of models couldn't be read.")?
        .iter()
        .filter_map(|m| {
            let id = m["id"].as_str()?.to_string();
            Some(ModelInfo {
                name: m["name"].as_str().unwrap_or(&id).to_string(),
                provider: id.split('/').next().unwrap_or("").to_string(),
                context_length: m["context_length"].as_i64(),
                prompt_per_million: per_million(&m["pricing"]["prompt"]),
                completion_per_million: per_million(&m["pricing"]["completion"]),
                id,
            })
        })
        .collect();
    out.sort_by(|a, b| (&a.provider, &a.name).cmp(&(&b.provider, &b.name)));
    Ok(out)
}

/// Fetch the models; flags the chosen one when it is no longer offered.
// Spec: counsel.SET-5, counsel.SET-6
pub(crate) async fn models(state: &AppState) -> Result<Vec<ModelInfo>, String> {
    let resp = http()?
        .get(MODELS_URL)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|_| "OpenRouter can't be reached, so its models can't be listed. The chosen model is kept.".to_string())?;
    let status = resp.status().as_u16();
    let body = resp.text().await.map_err(|e| e.to_string())?;
    if status != 200 {
        return Err(format!("OpenRouter answered {status} when asked for its models: {}. The chosen model is kept.", error_message(&body)));
    }
    let list = parse_models(&body)?;
    let chosen = state.settings.lock().map_err(|e| e.to_string())?.analyst_model.clone();
    if let Some(m) = chosen {
        let missing = !list.iter().any(|x| x.id == m);
        state.update_settings(|s| s.analyst_model_missing = missing)?;
    }
    Ok(list)
}

/// Check a saved key with its service.
// Spec: counsel.SET-2, counsel.SET-7, dial.CHG-3, STM-3
pub(crate) async fn check_key(state: &AppState, provider: Provider) -> Result<KeyCheck, String> {
    let Some(key) = state.settings.lock().map_err(|e| e.to_string())?.api_key(provider) else {
        return Ok(KeyCheck { accepted: false, reason: Some("No key is saved.".into()), credit_remaining: None });
    };
    let req = match provider {
        Provider::OpenRouter => http()?.get(KEY_URL).bearer_auth(&key),
        Provider::Anthropic => http()?.get(ANTHROPIC_MODELS_URL).header("x-api-key", &key).header("anthropic-version", crate::claude::API_VERSION),
    };
    let resp = match req.timeout(Duration::from_secs(30)).send().await {
        Ok(r) => r,
        Err(_) => {
            return Ok(KeyCheck { accepted: false, reason: Some(format!("{} can't be reached, so the key wasn't checked. Check the network connection.", provider.label())), credit_remaining: None })
        }
    };
    let status = resp.status().as_u16();
    let body = resp.text().await.unwrap_or_default();
    Ok(key_check(provider, status, &body))
}

pub fn key_check(provider: Provider, status: u16, body: &str) -> KeyCheck {
    match status {
        200 => {
            let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            let credit = match provider {
                Provider::OpenRouter => v["data"]["limit_remaining"].as_f64(),
                Provider::Anthropic => None,
            };
            KeyCheck { accepted: true, reason: None, credit_remaining: credit }
        }
        401 | 403 => KeyCheck { accepted: false, reason: Some(format!("{} didn't accept the key. Check that it was copied whole.", provider.label())), credit_remaining: None },
        s => KeyCheck { accepted: false, reason: Some(format!("{} answered {s}: {}", provider.label(), error_message(body))), credit_remaining: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spec: counsel.CHT-9
    #[test]
    fn a_chat_is_first_named_by_its_first_message() {
        assert_eq!(first_message_title("  Why is my\nlager so high?  "), "Why is my lager so high?");
        let long = "Which of my holdings are missing a year-end price for 2022, and where could I find one";
        let t = first_message_title(long);
        assert!(t.ends_with('…') && t.chars().count() <= 61, "{t}");
        assert!(long.starts_with(t.trim_end_matches('…')));
        assert_eq!(first_message_title(""), "Untitled chat");
        assert!(is_label_only("User:") && is_label_only("") && !is_label_only("Lager: 2023"));
    }

    #[test]
    fn the_stream_puts_together_text_and_tool_calls() {
        let mut sse = Sse::default();
        let mut turn = Turn::default();
        let body = concat!(
            ": OPENROUTER PROCESSING\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Lad mig \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"se.\"}}]}\n",
            "\ndata: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"query\",\"arguments\":\"{\\\"sql\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"SELECT 1\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        );
        // Split mid-line, as the network does.
        let (a, b) = body.split_at(70);
        let mut deltas = vec![];
        for part in [a, b] {
            for v in sse.push(part.as_bytes()) {
                deltas.extend(turn.apply(&v));
            }
        }
        assert_eq!(deltas, ["Lad mig ", "se."]);
        assert_eq!(turn.text, "Lad mig se.");
        assert_eq!(turn.calls, vec![Call { id: "c1".into(), name: "query".into(), arguments: "{\"sql\":\"SELECT 1\"}".into() }]);
        assert_eq!(turn.finish.as_deref(), Some("tool_calls"));
        let m = turn.message();
        assert_eq!(m["tool_calls"][0]["function"]["name"], "query");
        let mut err = Turn::default();
        err.apply(&json!({"error": {"code": 429, "message": "Rate limit exceeded"}}));
        assert_eq!(err.error, Some((Some(429), "Rate limit exceeded".into())));
    }

    // Spec: counsel.AGT-4, counsel.CHT-6
    #[test]
    fn failures_are_told_apart() {
        let m = "openai/gpt-5";
        assert_eq!(classify(Some(401), "No auth credentials found", m).0, ErrorKind::Key);
        assert_eq!(classify(Some(402), "Insufficient credits", m).0, ErrorKind::Credit);
        assert_eq!(classify(Some(429), "Rate limit exceeded", m).0, ErrorKind::RateLimit);
        assert_eq!(classify(Some(404), "No endpoints found for openai/gpt-5.", m).0, ErrorKind::Model);
        assert_eq!(classify(Some(400), "openai/gpt-9 is not a valid model ID", m).0, ErrorKind::Model);
        assert_eq!(classify(None, "", m).0, ErrorKind::Network);
        let (k, msg) = classify(Some(400), "This endpoint's maximum context length is 128000 tokens.", m);
        assert_eq!(k, ErrorKind::TooLong);
        assert!(msg.contains("new chat"));
        assert_eq!(classify(Some(500), "Internal", m).0, ErrorKind::Other);
    }

    // Spec: counsel.ACT-9, UI-7
    #[test]
    fn only_places_of_the_app_open() {
        assert!(valid_path("/holdings/IE00B4L5Y983"));
        assert!(valid_path("/settings/analyst"));
        assert!(!valid_path("/holdings/../settings"));
        assert!(!valid_path("https://example.com"));
    }

    // Spec: counsel.IDN-1, counsel.IDN-2, counsel.IDN-3, counsel.DAT-8, ANL-6, ANL-7
    #[test]
    fn instructions_and_messages_carry_what_they_must() {
        let ctx = SendContext { path: "/holdings/IE00B4L5Y983".into(), item: Some("IE00B4L5Y983".into()), time_zone: "Europe/Copenhagen".into(), now: "28 Nov 2026 14:05".into() };
        let p = system_prompt("openai/gpt-5", &ctx);
        for needle in ["your analyst", "an AI", "openai/gpt-5", "28 Nov 2026 14:05", "Europe/Copenhagen", "øre", "millionths", "computes no tax", PURPOSE] {
            assert!(p.contains(needle), "{needle}");
        }
        let m = user_message("Hvorfor?", &ctx);
        assert!(m["content"].as_str().unwrap().contains("/holdings/IE00B4L5Y983"));
        let names: Vec<_> = tools().as_array().unwrap().iter().map(|t| t["function"]["name"].as_str().unwrap().to_string()).collect();
        for n in &names {
            if n.starts_with("set_") || n == "update_market_prices" || n == "fetch_fx_rates" {
                assert!(action_from(n, &json!({})).is_some(), "{n} is an action");
            }
        }
        assert!(!names.iter().any(|n| n.contains("clear") || n.contains("import") || n.contains("key")), "ANL-3");
    }

    #[test]
    fn tool_arguments_become_actions() {
        let a = action_from("set_price", &json!({"isin": "ie00b4l5y983", "year": 2022, "price": 30864})).unwrap().unwrap();
        assert_eq!(a, Action::SetPrice { isin: "IE00B4L5Y983".into(), year: 2022, price: Some(30864) });
        assert!(action_from("set_price", &json!({"isin": "X"})).unwrap().is_err());
    }

    // Spec: counsel.SET-3, counsel.SET-2, counsel.SET-7
    #[test]
    fn models_and_key_checks_are_read() {
        let body = r#"{"data":[{"id":"openai/gpt-5","name":"OpenAI: GPT-5","context_length":400000,"pricing":{"prompt":"0.00000125","completion":"0.00001"}},{"id":"anthropic/claude-opus-5.5","name":"Anthropic: Claude Opus 5.5","context_length":1000000,"pricing":{"prompt":"0.000005","completion":"0.000025"}}]}"#;
        let m = parse_models(body).unwrap();
        assert_eq!(m[0].provider, "anthropic");
        assert_eq!(m[1].context_length, Some(400000));
        assert!((m[1].prompt_per_million.unwrap() - 1.25).abs() < 1e-9);
        assert!((m[1].completion_per_million.unwrap() - 10.0).abs() < 1e-9);
        let ok = key_check(Provider::OpenRouter, 200, r#"{"data":{"label":"x","limit_remaining":12.5}}"#);
        assert!(ok.accepted && ok.credit_remaining == Some(12.5));
        assert!(!key_check(Provider::Anthropic, 401, "{}").accepted);
        assert!(key_check(Provider::Anthropic, 200, "{}").accepted);
    }

    fn state() -> AppState {
        let mut ledger = crate::ledger::Ledger::default();
        ledger.prices.insert("IE00B4L5Y983".into(), std::collections::BTreeMap::from([(2022, 30_864)]));
        let mut db = crate::db::open_in_memory().unwrap();
        crate::db::save(&mut db, &ledger, crate::db::ALL).unwrap();
        chats::create(&mut db, "c", 1).unwrap();
        AppState {
            ledger: Mutex::new(ledger),
            db: Mutex::new(db),
            db_path: std::env::temp_dir().join("wallstreet-unused.sqlite"),
            settings: Mutex::new(Default::default()),
            analyst: Runtime::default(),
            sync: Default::default(),
        }
    }

    fn run(state: &AppState, action: Action) -> (String, Vec<AnalystEvent>) {
        let events = Mutex::new(Vec::new());
        let emit = |e: AnalystEvent| events.lock().unwrap().push(e);
        let out = tauri::async_runtime::block_on(act(state, "c", action, &emit)).unwrap();
        (out, events.into_inner().unwrap())
    }

    fn price(state: &AppState, year: i32) -> Option<i64> {
        state.ledger.lock().unwrap().prices.get("IE00B4L5Y983").and_then(|m| m.get(&year)).copied()
    }

    fn change_id(events: &[AnalystEvent]) -> String {
        events
            .iter()
            .find_map(|e| match e {
                AnalystEvent::Item { item: ChatItem::Change { id, .. } | ChatItem::Proposal { id, .. } } => Some(id.clone()),
                _ => None,
            })
            .unwrap()
    }

    // Spec: counsel.CHT-9
    #[test]
    fn the_analyst_names_a_chat_only_while_it_has_its_first_name() {
        let s = state();
        let first = "Why is my lager so high this year?";
        with_db(&s, |c| chats::add_item(c, "c", &ChatItem::User { text: first.into() }, 1).map(|_| ())).unwrap();
        with_db(&s, |c| chats::rename(c, "c", &first_message_title(first))).unwrap();
        let events = Mutex::new(Vec::new());
        let emit = |e: AnalystEvent| events.lock().unwrap().push(e);
        assert!(name_chat(&s, "c", " \"Lager in 2026.\" ", &emit).is_ok());
        assert_eq!(with_db(&s, |c| chats::title(c, "c")).unwrap().as_deref(), Some("Lager in 2026"));
        assert!(events.lock().unwrap().contains(&AnalystEvent::Title { title: "Lager in 2026".into() }));
        // Named once: the name stays, whether the analyst or the user gave it.
        assert!(name_chat(&s, "c", "Something else", &emit).is_err());
        with_db(&s, |c| chats::rename(c, "c", "My own name")).unwrap();
        assert!(name_chat(&s, "c", "Something else", &emit).is_err());
        // A chat left with a bare label by the earlier naming can still be named.
        with_db(&s, |c| chats::rename(c, "c", "User:")).unwrap();
        assert!(name_chat(&s, "c", "Lager", &emit).is_ok());
    }

    // Spec: counsel.ACT-5, counsel.ACT-7
    #[test]
    fn a_change_applies_at_once_and_undoes_unless_changed_since() {
        let s = state();
        let (out, events) = run(&s, Action::SetPrice { isin: "IE00B4L5Y983".into(), year: 2023, price: Some(31_000) });
        assert!(out.starts_with("Done"));
        assert!(events.contains(&AnalystEvent::Changed {}));
        assert_eq!(price(&s, 2023), Some(31_000));
        let id = change_id(&events);
        assert!(undo(&s, &id).unwrap().undone);
        assert_eq!(price(&s, 2023), None);
        assert!(!undo(&s, &id).unwrap().undone, "an undone change can't be undone again");
        // Stored, so it survives a restart.
        assert_eq!(crate::db::load(&mut s.db.lock().unwrap()).unwrap().prices["IE00B4L5Y983"].get(&2023), None);
        let chat = chats::load(&mut s.db.lock().unwrap(), "c").unwrap();
        assert!(matches!(chat.items.last(), Some(ChatItem::Change { state: ChangeState::Undone, path: Some(p), .. }) if p == "/holdings/IE00B4L5Y983"));

        let (_, events) = run(&s, Action::SetPrice { isin: "IE00B4L5Y983".into(), year: 2024, price: Some(40_000) });
        let id = change_id(&events);
        // The user changes it again on a screen.
        s.update(&[crate::db::Table::ManualPrices], |l| Action::SetPrice { isin: "IE00B4L5Y983".into(), year: 2024, price: Some(41_000) }.apply(l)).unwrap();
        let r = undo(&s, &id).unwrap();
        assert!(!r.undone && r.reason.unwrap().contains("changed since"));
        assert_eq!(price(&s, 2024), Some(41_000), "undo changed nothing");
    }

    // Spec: counsel.ACT-6, ANL-4
    #[test]
    fn overwriting_waits_for_the_user() {
        let s = state();
        let (out, events) = run(&s, Action::SetPrice { isin: "IE00B4L5Y983".into(), year: 2022, price: None });
        assert!(out.starts_with("Proposed"));
        assert!(!events.contains(&AnalystEvent::Changed {}));
        assert_eq!(price(&s, 2022), Some(30_864), "nothing happens before the user confirms");
        let id = change_id(&events);
        confirm(&s, &id, false).unwrap();
        assert_eq!(price(&s, 2022), Some(30_864));
        assert!(confirm(&s, &id, true).is_err(), "decided already");
        let msgs = chats::messages(&mut s.db.lock().unwrap(), "c").unwrap();
        assert!(msgs.last().unwrap()["content"].as_str().unwrap().contains("declined"), "the analyst is told");

        let (_, events) = run(&s, Action::SetPrice { isin: "IE00B4L5Y983".into(), year: 2022, price: Some(1) });
        let id = change_id(&events);
        confirm(&s, &id, true).unwrap();
        assert_eq!(price(&s, 2022), Some(1));
        let chat = chats::load(&mut s.db.lock().unwrap(), "c").unwrap();
        assert!(matches!(chat.items.last(), Some(ChatItem::Proposal { state: ProposalState::Confirmed, .. })));

        // A proposal whose data changed since can't be confirmed blindly.
        let (_, events) = run(&s, Action::SetPrice { isin: "IE00B4L5Y983".into(), year: 2022, price: Some(2) });
        let id = change_id(&events);
        s.update(&[crate::db::Table::ManualPrices], |l| Action::SetPrice { isin: "IE00B4L5Y983".into(), year: 2022, price: Some(3) }.apply(l)).unwrap();
        assert!(confirm(&s, &id, true).is_err());
        assert_eq!(price(&s, 2022), Some(3));
    }

    // Spec: counsel.ACT-8
    #[test]
    fn a_failed_action_changes_nothing_and_says_why() {
        let s = state();
        let out = tauri::async_runtime::block_on(run_tool(&s, "c", &Call { id: "1".into(), name: "set_price".into(), arguments: r#"{"isin":"X","year":2022,"price":-5}"#.into() }, &|_| {}));
        assert!(out.starts_with("Failed") && out.contains("negative"));
        let out = tauri::async_runtime::block_on(run_tool(&s, "c", &Call { id: "2".into(), name: "open".into(), arguments: r#"{"path":"/nowhere"}"#.into() }, &|_| {}));
        assert!(out.starts_with("Failed"));
    }

    // Spec: counsel.IDN-1, counsel.IDN-2
    #[test]
    fn profession_and_purpose_follow_the_spec() {
        let root: Value = serde_json::from_str(include_str!("../../.spec/index.json")).unwrap();
        let values = root["imports"].as_array().unwrap().iter().find(|i| i["id"] == "counsel").unwrap()["values"].clone();
        let value = |id: &str| values.as_array().unwrap().iter().find(|v| v["id"] == id).unwrap()["value"].as_str().unwrap().to_string();
        assert_eq!(value("counsel.profession"), PROFESSION);
        assert_eq!(value("counsel.purpose"), PURPOSE);
    }
}

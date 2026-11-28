//! The analyst's SQL: a second connection to the app's database, opened read-only,
//! that runs one statement that reads, on the tables the analyst may see. The app's
//! own connection (Diesel) is untouched; this one can't change anything, and an
//! authorizer refuses whatever isn't reading a visible table.

use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use serde_json::Value;

/// What each table the analyst can read holds, and the columns whose meaning or
/// unit their names don't make plain. Only these tables are listed or readable;
/// everything else (settings with the API keys, the database's bookkeeping, the
/// chats themselves) is hidden.
// Spec: counsel.DAT-5, counsel.DAT-6, ANL-5, ANL-6
/// A table: its name, what it holds, and notes on its columns.
pub type TableDoc = (&'static str, &'static str, &'static [(&'static str, &'static str)]);

pub const TABLES: &[TableDoc] = &[
    (
        "transactions",
        "Every row of the imported Nordnet transaction exports, one per transaction, in every depot (cancelled ones included).",
        &[
            ("key", "Unique key: depot and Nordnet's id."),
            ("depot", "The Nordnet depot (account number) the transaction is in."),
            ("trade_date", "Trade date, YYYY-MM-DD."),
            ("kind", "buy, sell, dividend, deposit, withdrawal, interest, tax, corporateAction or other."),
            ("raw_type", "Nordnet's own transaction type, e.g. KØBT, SOLGT, UDBYTTE."),
            ("qty", "Units, unsigned, in millionths of a unit (1 unit = 1000000)."),
            ("qty_signed", "Units in millionths, positive in and negative out of the depot."),
            ("total_qty", "Units held after the transaction, in millionths, if Nordnet gives it."),
            ("purchase_value", "Nordnet's purchase value, in øre, if given."),
            ("amount", "The amount settled, in whole øre (100 øre = 1 krone), in `currency`; negative is money out."),
            ("currency", "The settlement currency of `amount` and `fees`."),
            ("fees", "Fees in whole øre of `currency`."),
            ("cancelled", "1 if Nordnet cancelled the transaction; such rows don't count."),
        ],
    ),
    ("imports", "Each imported transaction file: when, how many rows, how many were added or updated.", &[("imported_at", "Unix time in seconds.")]),
    ("positivliste", "SKAT's positivliste: ISINs of investment companies whose gains are aktieindkomst under lagerbeskatning.", &[]),
    (
        "classification_overrides",
        "Tax classifications the user set by hand, overriding the positivliste.",
        &[("classification", "realisation, lagerAktie or lagerKapital.")],
    ),
    (
        "depots",
        "The type and name the user gave each Nordnet depot.",
        &[("kind", "frit, aktiesparekonto, ratepension, livrente, aldersopsparing or excluded; empty means frit."), ("label", "The user's name for the depot.")],
    ),
    (
        "manual_prices",
        "Year-end prices the user typed or registered from a statement; they win over market prices.",
        &[("price", "Price per whole unit at the end of `year`, in whole øre (DKK)."), ("note", "Where the price came from, e.g. a statement's file name.")],
    ),
    ("manual_fx_rates", "Exchange rates the user set for a currency and year.", &[("rate", "Millionths of a krone per unit of `currency` (7460000 = 7.46 DKK).")]),
    ("transfer_costs", "Acquisition costs the user gave for transfers in that had none.", &[("tx_key", "The transaction's key."), ("cost", "Cost in whole øre.")]),
    ("symbols", "The market-data symbol (Yahoo Finance) used for each ISIN.", &[("manual", "1 if the user chose the symbol.")]),
    (
        "market_prices",
        "Year-end (or, for the current year, latest) market prices fetched for each ISIN.",
        &[
            ("price", "Price per whole unit in whole øre (DKK), converted."),
            ("native", "The price in the instrument's own currency."),
            ("fx", "The DKK per unit of `currency` used to convert."),
            ("date", "The trading day the price is from, YYYY-MM-DD."),
        ],
    ),
    ("fx_reference", "ECB reference exchange rates by day.", &[("rate", "Millionths of a krone per unit of `currency`.")]),
    ("fx_fetched", "When reference rates were last fetched for a currency and year.", &[("fetched_at", "Unix time in seconds.")]),
];

fn visible(table: &str) -> bool {
    TABLES.iter().any(|(name, ..)| name.eq_ignore_ascii_case(table))
}

/// One column of a visible table.
#[derive(Debug, Clone, Serialize)]
pub struct Column {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TableInfo {
    pub name: String,
    pub description: String,
    pub columns: Vec<Column>,
}

/// The result of one query.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Rows {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    /// More rows than were returned, or stopped by the time limit.
    pub truncated: bool,
    pub note: Option<String>,
}

fn open(path: &Path) -> Result<Connection, String> {
    // Spec: counsel.DAT-1
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(|e| format!("Couldn't open the database to read: {e}"))
}

/// The tables the analyst can read, with their columns and types.
// Spec: counsel.DAT-4, counsel.DAT-5, counsel.DAT-6
pub fn list_tables(path: &Path) -> Result<Vec<TableInfo>, String> {
    let conn = open(path)?;
    let mut out = Vec::new();
    for (name, description, notes) in TABLES {
        let mut stmt = conn.prepare(&format!("PRAGMA table_info({name})")).map_err(|e| e.to_string())?;
        let columns = stmt
            .query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .map(|(col, kind)| Column {
                description: notes.iter().find(|(c, _)| *c == col).map(|(_, d)| d.to_string()),
                name: col,
                kind,
            })
            .collect();
        out.push(TableInfo { name: name.to_string(), description: description.to_string(), columns });
    }
    Ok(out)
}

/// Run one statement that reads, returning at most `max_rows` rows and stopping
/// after `timeout`. Anything else is refused with the reason.
// Spec: counsel.DAT-1, counsel.DAT-2, counsel.DAT-3, counsel.DAT-6
pub fn query(path: &Path, sql: &str, max_rows: usize, timeout: Duration) -> Result<Rows, String> {
    let mut conn = open(path)?;
    let sql = sql.trim().trim_end_matches(';').trim();
    // One statement only: checked before the authorizer, which would otherwise
    // answer for the second statement first.
    conn.prepare(sql).map(drop).or_else(|e| match e {
        rusqlite::Error::MultipleStatement => Err(refusal(&e)),
        _ => Ok(()),
    })?;
    // Every real table that isn't visible is hidden. Names that aren't tables
    // (a CTE's) can be read: they hold only what was read to make them.
    let hidden: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type IN ('table', 'view')")
        .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<String>, _>>())
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|t| !visible(t))
        .map(|t| t.to_lowercase())
        .collect();
    conn.authorizer(Some(move |ctx: AuthContext<'_>| match ctx.action {
        AuthAction::Select | AuthAction::Recursive | AuthAction::Function { .. } => Authorization::Allow,
        AuthAction::Read { table_name, .. } => {
            let t = table_name.to_lowercase();
            if t.starts_with("sqlite_") || t.starts_with("pragma_") || hidden.contains(&t) {
                Authorization::Deny
            } else {
                Authorization::Allow
            }
        }
        _ => Authorization::Deny,
    }))
    .map_err(|e| e.to_string())?;
    let started = Instant::now();
    conn.progress_handler(1000, Some(move || started.elapsed() > timeout)).map_err(|e| e.to_string())?;

    let mut stmt = conn.prepare(sql).map_err(|e| refusal(&e))?;
    if !stmt.readonly() {
        return Err("Only a statement that reads (SELECT or WITH … SELECT) can run.".into());
    }
    let columns: Vec<String> = stmt.column_names().map(String::from).collect();
    let n = columns.len();
    let mut out = Rows { columns, ..Default::default() };
    let mut rows = stmt.query([]).map_err(|e| refusal(&e))?;
    loop {
        match rows.next() {
            Ok(Some(row)) => {
                if out.rows.len() == max_rows {
                    out.truncated = true;
                    out.note = Some(format!("Only the first {max_rows} rows are returned; there are more."));
                    break;
                }
                out.rows.push((0..n).map(|i| row.get_ref(i).map(json).unwrap_or(Value::Null)).collect());
            }
            Ok(None) => break,
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::OperationInterrupted => {
                out.truncated = true;
                out.note = Some(format!("Stopped after {} seconds; the rows so far are returned.", timeout.as_secs_f32()));
                break;
            }
            Err(e) => return Err(refusal(&e)),
        }
    }
    Ok(out)
}

fn refusal(e: &rusqlite::Error) -> String {
    match e {
        rusqlite::Error::MultipleStatement => "Only one statement can run at a time.".into(),
        rusqlite::Error::SqliteFailure(f, msg) if f.code == rusqlite::ErrorCode::AuthorizationForStatementDenied => format!(
            "Not allowed: only reading the tables listed by list_tables is ({}).",
            msg.as_deref().unwrap_or("not authorized")
        ),
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ReadOnly => "The database is read-only here.".into(),
        e => e.to_string(),
    }
}

fn json(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => Value::from(f),
        ValueRef::Text(t) => Value::from(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Value::from(format!("<{} bytes>", b.len())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real file (the read-only connection can't share an in-memory database),
    /// built by the app's own migrations, with a key in the settings.
    fn db() -> (std::path::PathBuf, diesel::sqlite::SqliteConnection) {
        use diesel::connection::SimpleConnection;
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("wallstreet-sqlread-{}-{n}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut c = crate::db::open(&path).unwrap();
        c.batch_execute(
            "INSERT INTO settings VALUES ('reader.openrouter_api_key', 'sk-or-secret');
             INSERT INTO manual_prices VALUES ('X', 2022, 30864, NULL);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 600)
             INSERT INTO transfer_costs SELECT 'k' || i, i FROM n;",
        )
        .unwrap();
        (path, c)
    }

    const T: Duration = Duration::from_secs(5);

    // Spec: counsel.DAT-1, counsel.DAT-2
    #[test]
    fn reads_and_refuses_anything_else() {
        let (p, _c) = db();
        let r = query(&p, "SELECT isin, price FROM manual_prices;", 500, T).unwrap();
        assert_eq!(r.columns, ["isin", "price"]);
        assert_eq!(r.rows, vec![vec![Value::from("X"), Value::from(30864)]]);
        for sql in ["DELETE FROM manual_prices", "UPDATE manual_prices SET price = 1", "INSERT INTO imports (file_name, imported_at, rows, added, updated) VALUES ('a', 1, 1, 1, 1)", "DROP TABLE manual_prices", "PRAGMA journal_mode = DELETE", "ATTACH ':memory:' AS x", "CREATE TABLE x (a)"] {
            assert!(query(&p, sql, 500, T).is_err(), "{sql} must be refused");
        }
        assert!(query(&p, "SELECT 1; DELETE FROM manual_prices", 500, T).unwrap_err().contains("one statement"));
        assert_eq!(query(&p, "SELECT count(*) FROM manual_prices", 500, T).unwrap().rows[0][0], Value::from(1));
        // A CTE over a visible table reads fine.
        let r = query(&p, "WITH t AS (SELECT cost FROM transfer_costs) SELECT max(cost) FROM t", 500, T).unwrap();
        assert_eq!(r.rows[0][0], Value::from(600));
    }

    // Spec: counsel.DAT-6, ANL-5
    #[test]
    fn hidden_tables_are_neither_listed_nor_readable() {
        let (p, _c) = db();
        for sql in [
            "SELECT * FROM settings",
            "SELECT value FROM settings WHERE key LIKE '%key%'",
            "SELECT * FROM meta",
            "SELECT * FROM __diesel_schema_migrations",
            "SELECT sql FROM sqlite_master",
            "SELECT name FROM sqlite_schema",
            "SELECT * FROM pragma_table_info('settings')",
            "SELECT * FROM chats",
            "SELECT (SELECT value FROM settings LIMIT 1)",
        ] {
            let e = query(&p, sql, 500, T);
            assert!(e.is_err(), "{sql} must be refused, got {e:?}");
        }
        let names: Vec<_> = list_tables(&p).unwrap().into_iter().map(|t| t.name).collect();
        assert!(!names.iter().any(|n| n == "settings" || n == "meta" || n.starts_with("chat")));
        assert!(names.contains(&"transactions".to_string()));
        let tx = list_tables(&p).unwrap().into_iter().find(|t| t.name == "transactions").unwrap();
        assert!(tx.columns.iter().any(|c| c.name == "amount" && c.description.as_deref().unwrap_or("").contains("øre")));
    }

    // Spec: counsel.DAT-3
    #[test]
    fn rows_are_capped_and_long_queries_stopped() {
        let (p, _c) = db();
        let r = query(&p, "SELECT * FROM transfer_costs", 500, T).unwrap();
        assert_eq!(r.rows.len(), 500);
        assert!(r.truncated && r.note.is_some());
        let slow = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";
        let started = Instant::now();
        let r = query(&p, slow, 500, Duration::from_millis(200)).unwrap();
        assert!(r.truncated && started.elapsed() < Duration::from_secs(3));
    }
}

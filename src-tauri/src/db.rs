//! Persistence: one SQLite database through Diesel, holding the ledger and the
//! settings, API keys included. The schema is the migrations in `migrations/`,
//! embedded in the app and run when the database is opened.
//!
//! The app works on an in-memory `Ledger`; a change is made on a copy, the tables
//! it touched are written in one transaction, and only then does the copy replace
//! the ledger in memory. So memory and disk never disagree, and a failed write
//! leaves both as they were.

use std::collections::BTreeMap;
use std::path::Path;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;
use diesel_migrations::{embed_migrations, EmbeddedMigrations, MigrationHarness};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::ledger::{ImportRecord, Ledger, MarketPrice, SymbolInfo, LEDGER_VERSION};
use crate::nordnet::Transaction;
use crate::positivliste::{PositivEntry, Positivliste};
use crate::schema;
use crate::settings::Settings;

pub const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");

/// The database file in the app's data folder.
pub const FILE_NAME: &str = "wallstreet.sqlite";

type DbResult<T> = Result<T, String>;

/// A new id for a row the app makes up a key for: a UUIDv7, which no other device
/// makes, in time order.
// Spec: SNC-3
pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

fn err(e: impl std::fmt::Display) -> String {
    format!("Database: {e}")
}

/// Open (creating if needed) the database and bring its schema up to date.
// Spec: APP-3, ENG-11, keel.ENG-1
pub fn open(path: &Path) -> DbResult<SqliteConnection> {
    let url = path.to_str().ok_or("Database path is not valid UTF-8")?;
    let mut conn = SqliteConnection::establish(url).map_err(err)?;
    conn.batch_execute("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000;")
        .map_err(err)?;
    migrate(&mut conn)?;
    #[cfg(unix)]
    {
        // Keys live in here: readable by the user only.
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(conn)
}

/// An in-memory database, for tests.
pub fn open_in_memory() -> DbResult<SqliteConnection> {
    let mut conn = SqliteConnection::establish(":memory:").map_err(err)?;
    migrate(&mut conn)?;
    Ok(conn)
}

/// Run the pending migrations one at a time, letting sync re-create its triggers
/// after each, then bring sync's record of the rows up to date.
// Spec: SNC-5, tandem.TRG-2, tandem.TRG-3
pub fn migrate(conn: &mut SqliteConnection) -> DbResult<()> {
    loop {
        let pending = conn.pending_migrations(MIGRATIONS).map_err(err)?;
        let Some(next) = pending.first() else { break };
        conn.run_migration(next.as_ref()).map_err(err)?;
        if let Err(e) = crate::sync::store::after_migration(conn) {
            crate::sync::store::note_problem(e);
        }
    }
    // Sync's own record failing never keeps the app from its data.
    if let Err(e) = crate::sync::store::after_migrations(conn) {
        crate::sync::store::note_problem(e);
    }
    Ok(())
}

/// The groups of data the app writes. A command names the ones it changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    Transactions,
    Imports,
    Positivliste,
    Overrides,
    Depots,
    ManualPrices,
    ManualFx,
    TransferCosts,
    Symbols,
    MarketPrices,
    FxReference,
    FxFetched,
    Meta,
}

pub const ALL: &[Table] = &[
    Table::Transactions,
    Table::Imports,
    Table::Positivliste,
    Table::Overrides,
    Table::Depots,
    Table::ManualPrices,
    Table::ManualFx,
    Table::TransferCosts,
    Table::Symbols,
    Table::MarketPrices,
    Table::FxReference,
    Table::FxFetched,
    Table::Meta,
];

/// Enums are stored as their serde names (e.g. `"lagerAktie"`).
fn to_text<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
}

fn from_text<T: DeserializeOwned>(s: &str) -> DbResult<T> {
    serde_json::from_value(serde_json::Value::String(s.to_string())).map_err(|e| err(format!("'{s}': {e}")))
}

/// Rows per INSERT, well under SQLite's limit on bound variables.
const CHUNK: usize = 400;

macro_rules! replace_table {
    ($conn:expr, $table:path, $rows:expr) => {{
        diesel::delete($table).execute($conn)?;
        for chunk in $rows.chunks(CHUNK) {
            diesel::insert_into($table).values(chunk).execute($conn)?;
        }
    }};
}

#[derive(Insertable, Queryable, Selectable)]
#[diesel(table_name = schema::transactions)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct TxRow {
    key: String,
    nordnet_id: String,
    depot: String,
    trade_date: String,
    booking_date: String,
    kind: String,
    raw_type: String,
    name: String,
    isin: String,
    instrument_type: String,
    qty: i64,
    qty_signed: i64,
    total_qty: Option<i64>,
    purchase_value: Option<i64>,
    verification: String,
    amount: i64,
    currency: String,
    fees: i64,
    cancelled: bool,
    text: String,
}

#[derive(Insertable)]
#[diesel(table_name = schema::imports)]
struct NewImport {
    id: String,
    file_name: String,
    imported_at: i64,
    rows: i32,
    added: i32,
    updated: i32,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = schema::imports)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct ImportRow {
    id: String,
    file_name: String,
    imported_at: i64,
    rows: i32,
    added: i32,
    updated: i32,
}

#[derive(Insertable, Queryable, Selectable)]
#[diesel(table_name = schema::symbols)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct SymbolRow {
    isin: String,
    symbol: String,
    exchange: String,
    currency: String,
    name: String,
    manual: bool,
}

#[derive(Insertable, Queryable, Selectable)]
#[diesel(table_name = schema::market_prices)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct MarketPriceRow {
    isin: String,
    year: i32,
    price: i64,
    native: f64,
    currency: String,
    fx: f64,
    date: String,
    symbol: String,
}

fn write_table(c: &mut SqliteConnection, l: &Ledger, t: Table) -> QueryResult<()> {
    use schema::*;
    match t {
        Table::Transactions => {
            let rows: Vec<TxRow> = l
                .transactions
                .values()
                .map(|t| TxRow {
                    key: t.key.clone(),
                    nordnet_id: t.nordnet_id.clone(),
                    depot: t.depot.clone(),
                    trade_date: t.trade_date.clone(),
                    booking_date: t.booking_date.clone(),
                    kind: to_text(&t.kind),
                    raw_type: t.raw_type.clone(),
                    name: t.name.clone(),
                    isin: t.isin.clone(),
                    instrument_type: t.instrument_type.clone(),
                    qty: t.qty,
                    qty_signed: t.qty_signed,
                    total_qty: t.total_qty,
                    purchase_value: t.purchase_value,
                    verification: t.verification.clone(),
                    amount: t.amount,
                    currency: t.currency.clone(),
                    fees: t.fees,
                    cancelled: t.cancelled,
                    text: t.text.clone(),
                })
                .collect();
            replace_table!(c, transactions::table, rows);
        }
        Table::Imports => {
            let rows: Vec<NewImport> = l
                .imports
                .iter()
                .map(|i| NewImport {
                    id: if i.id.is_empty() { new_id() } else { i.id.clone() },
                    file_name: i.file_name.clone(),
                    imported_at: i.imported_at_unix as i64,
                    rows: i.rows as i32,
                    added: i.added as i32,
                    updated: i.updated as i32,
                })
                .collect();
            replace_table!(c, imports::table, rows);
        }
        Table::Positivliste => {
            let rows: Vec<_> = l
                .positivliste
                .iter()
                .flat_map(|p| p.entries.iter())
                .map(|(isin, e)| (positivliste::isin.eq(isin), positivliste::name.eq(&e.name)))
                .collect();
            replace_table!(c, positivliste::table, rows);
            write_table(c, l, Table::Meta)?;
        }
        Table::Overrides => {
            let rows: Vec<_> = l
                .overrides
                .iter()
                .map(|(isin, k)| (classification_overrides::isin.eq(isin), classification_overrides::classification.eq(to_text(k))))
                .collect();
            replace_table!(c, classification_overrides::table, rows);
        }
        Table::Depots => {
            let mut depots_: BTreeMap<&String, (Option<String>, Option<String>)> = BTreeMap::new();
            for (d, k) in &l.depot_kinds {
                depots_.entry(d).or_default().0 = Some(to_text(k));
            }
            for (d, label_) in &l.depot_labels {
                depots_.entry(d).or_default().1 = Some(label_.clone());
            }
            let rows: Vec<_> = depots_
                .into_iter()
                .map(|(d, (k, lab))| (depots::depot.eq(d), depots::kind.eq(k), depots::label.eq(lab)))
                .collect();
            replace_table!(c, depots::table, rows);
        }
        Table::ManualPrices => {
            let rows: Vec<_> = l
                .prices
                .iter()
                .flat_map(|(isin, years)| years.iter().map(move |(y, p)| (isin, *y, *p)))
                .map(|(isin, y, p)| {
                    let note_ = l.price_notes.get(isin).and_then(|m| m.get(&y)).cloned();
                    (manual_prices::isin.eq(isin), manual_prices::year.eq(y), manual_prices::price.eq(p), manual_prices::note.eq(note_))
                })
                .collect();
            replace_table!(c, manual_prices::table, rows);
        }
        Table::ManualFx => {
            let rows: Vec<_> = l
                .fx_rates
                .iter()
                .flat_map(|(cur, years)| years.iter().map(move |(y, r)| (cur, *y, *r)))
                .map(|(cur, y, r)| (manual_fx_rates::currency.eq(cur), manual_fx_rates::year.eq(y), manual_fx_rates::rate.eq(r)))
                .collect();
            replace_table!(c, manual_fx_rates::table, rows);
        }
        Table::TransferCosts => {
            let rows: Vec<_> =
                l.transfer_costs.iter().map(|(k, v)| (transfer_costs::tx_key.eq(k), transfer_costs::cost.eq(*v))).collect();
            replace_table!(c, transfer_costs::table, rows);
        }
        Table::Symbols => {
            let rows: Vec<SymbolRow> = l
                .symbols
                .iter()
                .map(|(isin, s)| SymbolRow {
                    isin: isin.clone(),
                    symbol: s.symbol.clone(),
                    exchange: s.exchange.clone(),
                    currency: s.currency.clone(),
                    name: s.name.clone(),
                    manual: s.manual,
                })
                .collect();
            replace_table!(c, symbols::table, rows);
        }
        Table::MarketPrices => {
            let rows: Vec<MarketPriceRow> = l
                .market_prices
                .iter()
                .flat_map(|(isin, years)| {
                    years.iter().map(move |(y, p)| MarketPriceRow {
                        isin: isin.clone(),
                        year: *y,
                        price: p.price,
                        native: p.native,
                        currency: p.currency.clone(),
                        fx: p.fx,
                        date: p.date.clone(),
                        symbol: p.symbol.clone(),
                    })
                })
                .collect();
            replace_table!(c, market_prices::table, rows);
            write_table(c, l, Table::Meta)?;
        }
        Table::FxReference => {
            let rows: Vec<_> = l
                .fx_reference
                .iter()
                .flat_map(|(cur, days)| days.iter().map(move |(d, r)| (cur, d, *r)))
                .map(|(cur, d, r)| (fx_reference::currency.eq(cur), fx_reference::date.eq(d), fx_reference::rate.eq(r)))
                .collect();
            replace_table!(c, fx_reference::table, rows);
        }
        Table::FxFetched => {
            let rows: Vec<_> = l
                .fx_fetched
                .iter()
                .flat_map(|(cur, years)| years.iter().map(move |(y, t)| (cur, *y, *t as i64)))
                .map(|(cur, y, t)| (fx_fetched::currency.eq(cur), fx_fetched::year.eq(y), fx_fetched::fetched_at.eq(t)))
                .collect();
            replace_table!(c, fx_fetched::table, rows);
        }
        Table::Meta => {
            let mut kv: Vec<(String, String)> = vec![("ledger.version".into(), l.version.max(LEDGER_VERSION).to_string())];
            if let Some(t) = l.market_updated_at {
                kv.push(("market.updated_at".into(), t.to_string()));
            }
            if let Some(p) = &l.positivliste {
                kv.push(("positivliste.source_file".into(), p.source_file.clone()));
                kv.push(("positivliste.imported_at".into(), p.imported_at_unix.to_string()));
            }
            let rows: Vec<_> = kv.iter().map(|(k, v)| (meta::key.eq(k), meta::value.eq(v))).collect();
            replace_table!(c, meta::table, rows);
        }
    }
    Ok(())
}

/// Write the given tables of `ledger` in one transaction.
// Spec: ENG-11
pub fn save(conn: &mut SqliteConnection, ledger: &Ledger, tables: &[Table]) -> DbResult<()> {
    conn.transaction::<_, diesel::result::Error, _>(|c| {
        for t in tables {
            write_table(c, ledger, *t)?;
        }
        Ok(())
    })
    .map_err(err)
}

/// Read the whole ledger.
pub fn load(conn: &mut SqliteConnection) -> DbResult<Ledger> {
    use schema::*;
    let mut l = Ledger { version: LEDGER_VERSION, ..Default::default() };

    for r in transactions::table.select(TxRow::as_select()).load(conn).map_err(err)? {
        l.transactions.insert(r.key.clone(), Transaction {
            kind: from_text(&r.kind)?,
            key: r.key,
            nordnet_id: r.nordnet_id,
            depot: r.depot,
            trade_date: r.trade_date,
            booking_date: r.booking_date,
            raw_type: r.raw_type,
            name: r.name,
            isin: r.isin,
            instrument_type: r.instrument_type,
            qty: r.qty,
            qty_signed: r.qty_signed,
            total_qty: r.total_qty,
            purchase_value: r.purchase_value,
            verification: r.verification,
            amount: r.amount,
            currency: r.currency,
            fees: r.fees,
            cancelled: r.cancelled,
            text: r.text,
        });
    }
    l.imports = imports::table
        .order(imports::id)
        .select(ImportRow::as_select())
        .load(conn)
        .map_err(err)?
        .into_iter()
        .map(|r| ImportRecord {
            id: r.id,
            file_name: r.file_name,
            imported_at_unix: r.imported_at as u64,
            rows: r.rows as usize,
            added: r.added as usize,
            updated: r.updated as usize,
        })
        .collect();

    let meta_: BTreeMap<String, String> = meta::table.load::<(String, String)>(conn).map_err(err)?.into_iter().collect();
    l.market_updated_at = meta_.get("market.updated_at").and_then(|v| v.parse().ok());
    if let Some(v) = meta_.get("ledger.version").and_then(|v| v.parse().ok()) {
        l.version = v;
    }
    let entries: BTreeMap<String, PositivEntry> = positivliste::table
        .load::<(String, String)>(conn)
        .map_err(err)?
        .into_iter()
        .map(|(isin, name)| (isin, PositivEntry { name }))
        .collect();
    if let Some(source_file) = meta_.get("positivliste.source_file") {
        l.positivliste = Some(Positivliste {
            source_file: source_file.clone(),
            imported_at_unix: meta_.get("positivliste.imported_at").and_then(|v| v.parse().ok()).unwrap_or(0),
            entries,
        });
    }

    for (isin, k) in classification_overrides::table.load::<(String, String)>(conn).map_err(err)? {
        l.overrides.insert(isin, from_text(&k)?);
    }
    for (d, k, lab) in depots::table.load::<(String, Option<String>, Option<String>)>(conn).map_err(err)? {
        if let Some(k) = k {
            l.depot_kinds.insert(d.clone(), from_text(&k)?);
        }
        if let Some(lab) = lab {
            l.depot_labels.insert(d, lab);
        }
    }
    for (isin, y, p, note_) in manual_prices::table.load::<(String, i32, i64, Option<String>)>(conn).map_err(err)? {
        l.prices.entry(isin.clone()).or_default().insert(y, p);
        if let Some(n) = note_ {
            l.price_notes.entry(isin).or_default().insert(y, n);
        }
    }
    for (cur, y, r) in manual_fx_rates::table.load::<(String, i32, i64)>(conn).map_err(err)? {
        l.fx_rates.entry(cur).or_default().insert(y, r);
    }
    l.transfer_costs = transfer_costs::table.load::<(String, i64)>(conn).map_err(err)?.into_iter().collect();
    for s in symbols::table.select(SymbolRow::as_select()).load(conn).map_err(err)? {
        l.symbols.insert(s.isin, SymbolInfo { symbol: s.symbol, exchange: s.exchange, currency: s.currency, name: s.name, manual: s.manual });
    }
    for p in market_prices::table.select(MarketPriceRow::as_select()).load(conn).map_err(err)? {
        l.market_prices.entry(p.isin).or_default().insert(p.year, MarketPrice {
            price: p.price,
            native: p.native,
            currency: p.currency,
            fx: p.fx,
            date: p.date,
            symbol: p.symbol,
        });
    }
    for (cur, d, r) in fx_reference::table.load::<(String, String, i64)>(conn).map_err(err)? {
        l.fx_reference.entry(cur).or_default().insert(d, r);
    }
    for (cur, y, t) in fx_fetched::table.load::<(String, i32, i64)>(conn).map_err(err)? {
        l.fx_fetched.entry(cur).or_default().insert(y, t as u64);
    }
    Ok(l)
}

// ---------- Settings ----------

const PROVIDER: &str = "reader.provider";
const OPENROUTER_KEY: &str = "reader.openrouter_api_key";
const ANTHROPIC_KEY: &str = "reader.anthropic_api_key";
const OPENROUTER_MODEL: &str = "reader.openrouter_model";
const ANTHROPIC_MODEL: &str = "reader.anthropic_model";
const ANALYST_MODEL: &str = "analyst.model";
const ANALYST_MODEL_MISSING: &str = "analyst.model_missing";

// Spec: STM-3
pub fn load_settings(conn: &mut SqliteConnection) -> DbResult<Settings> {
    use schema::settings::dsl::*;
    let kv: BTreeMap<String, String> = settings.load::<(String, String)>(conn).map_err(err)?.into_iter().collect();
    Ok(Settings {
        provider: kv.get(PROVIDER).map(|v| from_text(v)).transpose()?.unwrap_or_default(),
        openrouter_api_key: kv.get(OPENROUTER_KEY).cloned(),
        anthropic_api_key: kv.get(ANTHROPIC_KEY).cloned(),
        openrouter_model: kv.get(OPENROUTER_MODEL).cloned(),
        anthropic_model: kv.get(ANTHROPIC_MODEL).cloned(),
        analyst_model: kv.get(ANALYST_MODEL).cloned(),
        analyst_model_missing: kv.get(ANALYST_MODEL_MISSING).is_some_and(|v| v == "1"),
    })
}

// Spec: STM-3
pub fn save_settings(conn: &mut SqliteConnection, s: &Settings) -> DbResult<()> {
    conn.transaction::<_, diesel::result::Error, _>(|c| write_settings(c, s)).map_err(err)
}

fn write_settings(c: &mut SqliteConnection, s: &Settings) -> QueryResult<()> {
    use schema::settings;
    let mut kv = vec![(PROVIDER, Some(to_text(&s.provider)))];
    kv.push((OPENROUTER_KEY, s.openrouter_api_key.clone()));
    kv.push((ANTHROPIC_KEY, s.anthropic_api_key.clone()));
    kv.push((OPENROUTER_MODEL, s.openrouter_model.clone()));
    kv.push((ANTHROPIC_MODEL, s.anthropic_model.clone()));
    kv.push((ANALYST_MODEL, s.analyst_model.clone()));
    kv.push((ANALYST_MODEL_MISSING, s.analyst_model_missing.then(|| "1".to_string())));
    let rows: Vec<_> = kv
        .into_iter()
        .filter_map(|(k, v)| v.map(|v| (settings::key.eq(k), settings::value.eq(v))))
        .collect();
    replace_table!(c, settings::table, rows);
    Ok(())
}

// ---------- Moving from the JSON files ----------

/// Whether the database has never held a ledger (no version recorded).
pub fn is_new(conn: &mut SqliteConnection) -> DbResult<bool> {
    use schema::meta;
    let n: i64 = meta::table.filter(meta::key.eq("ledger.version")).count().get_result(conn).map_err(err)?;
    Ok(n == 0)
}

/// On first start, move `ledger.json` and `settings.json` from `dir` into the
/// database in one transaction, then rename them to `*.migrated` as a backup. If
/// anything fails, the database stays empty and the files stay where they are.
// Spec: ENG-12
pub fn migrate_from_json(conn: &mut SqliteConnection, dir: &Path) -> DbResult<bool> {
    let ledger_json = dir.join("ledger.json");
    let settings_json = dir.join("settings.json");
    let ledger = if ledger_json.exists() {
        Ledger::load_json(&ledger_json)?
    } else {
        Ledger { version: LEDGER_VERSION, ..Default::default() }
    };
    let settings_ = if settings_json.exists() {
        let bytes = std::fs::read(&settings_json).map_err(err)?;
        serde_json::from_slice::<Settings>(&bytes).map_err(|e| err(format!("settings.json: {e}")))?
    } else {
        Settings::default()
    };
    conn.transaction::<_, diesel::result::Error, _>(|c| {
        for t in ALL {
            write_table(c, &ledger, *t)?;
        }
        write_settings(c, &settings_)
    })
    .map_err(err)?;
    let mut moved = false;
    for f in [ledger_json, settings_json] {
        if f.exists() {
            let backup = f.with_extension("json.migrated");
            std::fs::rename(&f, &backup).map_err(|e| err(format!("couldn't rename {}: {e}", f.display())))?;
            moved = true;
        }
    }
    Ok(moved)
}

/// Load a copy of a database file, leaving the file itself untouched (for tools
/// that read the app's data).
pub fn load_copy(path: &Path) -> DbResult<(Ledger, Settings)> {
    let tmp = std::env::temp_dir().join(format!("wallstreet-copy-{}.sqlite", std::process::id()));
    std::fs::copy(path, &tmp).map_err(err)?;
    let mut conn = open(&tmp)?;
    let out = (load(&mut conn)?, load_settings(&mut conn)?);
    drop(conn);
    let _ = std::fs::remove_file(&tmp);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::{Classification, DepotKind};
    use crate::nordnet::TxKind;
    use crate::settings::Provider;

    fn sample() -> Ledger {
        let mut l = Ledger { version: LEDGER_VERSION, ..Default::default() };
        let tx = Transaction {
            key: "D:1".into(),
            nordnet_id: "1".into(),
            depot: "D".into(),
            trade_date: "2024-01-02".into(),
            booking_date: "2024-01-03".into(),
            kind: TxKind::Buy,
            raw_type: "KØBT".into(),
            name: "Fund".into(),
            isin: "IE00B4L5Y983".into(),
            instrument_type: String::new(),
            qty: 1_500_000,
            qty_signed: 1_500_000,
            total_qty: Some(1_500_000),
            purchase_value: None,
            verification: "9".into(),
            amount: -100_000,
            currency: "DKK".into(),
            fees: 2_900,
            cancelled: false,
            text: "æøå".into(),
        };
        l.merge(vec![tx]);
        l.imports.push(ImportRecord { id: "019ac879-8b00-7975-9865-6946b7f1376f".into(), file_name: "a.csv".into(), imported_at_unix: 10, rows: 1, added: 1, updated: 0 });
        l.positivliste = Some(Positivliste {
            source_file: "ABIS.xlsx".into(),
            imported_at_unix: 20,
            entries: BTreeMap::from([("IE00B4L5Y983".into(), PositivEntry { name: "iShares".into() })]),
        });
        l.overrides.insert("X".into(), Classification::LagerKapital);
        l.depot_kinds.insert("ASK".into(), DepotKind::Aktiesparekonto);
        l.depot_labels.insert("D".into(), "Main".into());
        l.prices.insert("X".into(), BTreeMap::from([(2022, 30_864)]));
        l.price_notes.insert("X".into(), BTreeMap::from([(2022, "From a.pdf".to_string())]));
        l.fx_rates.insert("EUR".into(), BTreeMap::from([(2024, 7_460_000)]));
        l.transfer_costs.insert("D:2".into(), 12_345);
        l.symbols.insert("X".into(), SymbolInfo { symbol: "SXRT.DE".into(), exchange: "GER".into(), currency: "EUR".into(), name: "n".into(), manual: true });
        l.market_prices.insert("X".into(), BTreeMap::from([(2024, MarketPrice {
            price: 135_056,
            native: 181.04,
            currency: "EUR".into(),
            fx: 7.46,
            date: "2024-12-30".into(),
            symbol: "SXRT.DE".into(),
        })]));
        l.market_updated_at = Some(30);
        l.fx_reference.insert("EUR".into(), BTreeMap::from([("2024-12-30".to_string(), 7_460_000)]));
        l.fx_fetched.insert("EUR".into(), BTreeMap::from([(2024, 40)]));
        l
    }

    // Spec: ENG-11
    #[test]
    fn every_table_round_trips() {
        let mut c = open_in_memory().unwrap();
        let l = sample();
        save(&mut c, &l, ALL).unwrap();
        let back = load(&mut c).unwrap();
        assert_eq!(serde_json::to_value(&back).unwrap(), serde_json::to_value(&l).unwrap());
    }

    // Spec: ENG-11
    #[test]
    fn a_save_writes_only_the_tables_named() {
        let mut c = open_in_memory().unwrap();
        let mut l = sample();
        save(&mut c, &l, ALL).unwrap();
        l.prices.clear();
        l.transfer_costs.clear();
        save(&mut c, &l, &[Table::ManualPrices]).unwrap();
        let back = load(&mut c).unwrap();
        assert!(back.prices.is_empty());
        assert_eq!(back.transfer_costs.len(), 1, "an unnamed table is left as it was");
    }

    // Spec: STM-3
    #[test]
    fn settings_and_keys_round_trip() {
        let mut c = open_in_memory().unwrap();
        let mut s = Settings::default();
        s.provider = Provider::Anthropic;
        s.set_key(Provider::OpenRouter, Some("sk-or-1".into()));
        s.set_model(Provider::Anthropic, Some("claude-opus-5-5".into()));
        save_settings(&mut c, &s).unwrap();
        let back = load_settings(&mut c).unwrap();
        assert_eq!(back.provider, Provider::Anthropic);
        assert_eq!(back.api_key(Provider::OpenRouter).as_deref(), Some("sk-or-1"));
        assert_eq!(back.anthropic_model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(back.analyst_model, None);
        s.set_analyst_model(Some("openai/gpt-5".into()));
        s.analyst_model_missing = true;
        save_settings(&mut c, &s).unwrap();
        let back = load_settings(&mut c).unwrap();
        assert_eq!(back.analyst_model.as_deref(), Some("openai/gpt-5"));
        assert!(back.analyst_model_missing);
        s.set_key(Provider::OpenRouter, None);
        save_settings(&mut c, &s).unwrap();
        assert_eq!(load_settings(&mut c).unwrap().api_key(Provider::OpenRouter), None);
    }

    // Spec: ENG-12
    #[test]
    fn json_files_move_into_the_database_and_are_kept_as_backups() {
        let dir = std::env::temp_dir().join(format!("wallstreet-migrate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ledger.json"), serde_json::to_vec(&sample()).unwrap()).unwrap();
        std::fs::write(dir.join("settings.json"), br#"{"anthropicApiKey":"sk-ant-1"}"#).unwrap();
        let mut c = open(&dir.join(FILE_NAME)).unwrap();
        assert!(is_new(&mut c).unwrap());
        assert!(migrate_from_json(&mut c, &dir).unwrap());
        assert!(!is_new(&mut c).unwrap());
        assert_eq!(serde_json::to_value(load(&mut c).unwrap()).unwrap(), serde_json::to_value(sample()).unwrap());
        assert_eq!(load_settings(&mut c).unwrap().api_key(Provider::Anthropic).as_deref(), Some("sk-ant-1"));
        assert!(dir.join("ledger.json.migrated").exists() && !dir.join("ledger.json").exists());
        assert!(dir.join("settings.json.migrated").exists());
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

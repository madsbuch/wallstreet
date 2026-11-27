pub mod accounts;
pub mod analysis;
pub mod db;
pub mod claude;
pub mod ecb;
pub mod events;
pub mod fx;
pub mod ledger;
pub mod market;
pub mod model;
pub mod nasdaq;
pub mod nordnet;
pub mod openfigi;
pub mod openrouter;
pub mod positivliste;
pub mod rates;
pub mod schema;
pub mod reader;
pub mod settings;
pub mod statements;
pub mod yahoo;

use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;
use tauri::ipc::{InvokeBody, Request};
use tauri::{Manager, State};

use db::Table;
use ledger::{now_unix, Classification, DepotKind, ImportRecord, Ledger, MergeStats};
use positivliste::Positivliste;

struct AppState {
    /// The working copy of the ledger; the database is its storage.
    ledger: Mutex<Ledger>,
    db: Mutex<diesel::sqlite::SqliteConnection>,
    db_path: PathBuf,
    settings: Mutex<settings::Settings>,
}

impl AppState {
    /// Change the ledger: `f` works on a copy, the tables it touched are written in
    /// one transaction, and only then does the copy become the ledger.
    // Spec: ENG-11
    fn update<T>(&self, tables: &[Table], f: impl FnOnce(&mut Ledger) -> Result<T, String>) -> Result<T, String> {
        let mut ledger = self.ledger.lock().map_err(|e| e.to_string())?;
        let mut next = ledger.clone();
        let out = f(&mut next)?;
        let mut conn = self.db.lock().map_err(|e| e.to_string())?;
        db::save(&mut conn, &next, tables)?;
        *ledger = next;
        Ok(out)
    }

    /// Change the settings the same way.
    fn update_settings(&self, f: impl FnOnce(&mut settings::Settings)) -> Result<(), String> {
        let mut current = self.settings.lock().map_err(|e| e.to_string())?;
        let mut next = current.clone();
        f(&mut next);
        let mut conn = self.db.lock().map_err(|e| e.to_string())?;
        db::save_settings(&mut conn, &next)?;
        *current = next;
        Ok(())
    }
}

/// Files are sent from the frontend as a raw binary body, with the
/// URI-encoded file name in the `x-file-name` header.
fn file_from_request(request: &Request<'_>) -> Result<(String, Vec<u8>), String> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("Expected raw file bytes.".into());
    };
    let name = request
        .headers()
        .get("x-file-name")
        .and_then(|v| v.to_str().ok())
        .map(percent_decode)
        .unwrap_or_else(|| "file".into());
    Ok((name, bytes.clone()))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct IngestResult {
    file_name: String,
    rows: usize,
    stats: MergeStats,
    warnings: Vec<String>,
}

// Spec: LED-4
#[tauri::command]
async fn ingest_transactions(request: Request<'_>, state: State<'_, AppState>) -> Result<IngestResult, String> {
    let (file_name, bytes) = file_from_request(&request)?;
    let parsed = nordnet::parse(&bytes)?;
    let rows = parsed.transactions.len();
    let mut warnings = parsed.warnings;
    let stats = state.update(&[Table::Transactions, Table::Imports], |l| {
        let stats = l.merge(parsed.transactions);
        l.imports.push(ImportRecord {
            file_name: file_name.clone(),
            imported_at_unix: now_unix(),
            rows,
            added: stats.added,
            updated: stats.updated,
        });
        Ok(stats)
    })?;
    // Spec: FX-8, FX-11
    if let Err(e) = ensure_rates(&state, Default::default()).await {
        warnings.push(format!("Exchange rates weren't fetched: {e}"));
    }
    Ok(IngestResult { file_name, rows, stats, warnings })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PositivlisteSummary {
    source_file: String,
    imported_at_unix: u64,
    count: usize,
}

impl From<&Positivliste> for PositivlisteSummary {
    fn from(p: &Positivliste) -> Self {
        PositivlisteSummary {
            source_file: p.source_file.clone(),
            imported_at_unix: p.imported_at_unix,
            count: p.entries.len(),
        }
    }
}

// Spec: POS-3
#[tauri::command]
async fn ingest_positivliste(request: Request<'_>, state: State<'_, AppState>) -> Result<PositivlisteSummary, String> {
    let (source_file, bytes) = file_from_request(&request)?;
    let entries = positivliste::parse(bytes)?;
    let list = Positivliste { source_file, imported_at_unix: now_unix(), entries };
    let summary = PositivlisteSummary::from(&list);
    state.update(&[Table::Positivliste], |l| {
        l.positivliste = Some(list);
        Ok(())
    })?;
    Ok(summary)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    transaction_count: usize,
    accounts: Vec<accounts::Account>,
    depots: Vec<accounts::DepotInfo>,
    imports: Vec<ImportRecord>,
    positivliste: Option<PositivlisteSummary>,
    market_updated_at: Option<u64>,
    /// The statement reader's settings; never the keys themselves.
    reader: settings::ReaderView,
    data_path: String,
}

#[tauri::command]
fn get_status(state: State<'_, AppState>) -> Result<Status, String> {
    let l = state.ledger.lock().map_err(|e| e.to_string())?;
    Ok(Status {
        transaction_count: l.transactions.len(),
        accounts: accounts::accounts(&l),
        depots: accounts::depots(&l),
        imports: l.imports.iter().rev().take(20).cloned().collect(),
        positivliste: l.positivliste.as_ref().map(PositivlisteSummary::from),
        market_updated_at: l.market_updated_at,
        reader: state.settings.lock().map_err(|e| e.to_string())?.view(),
        data_path: state.db_path.display().to_string(),
    })
}

#[tauri::command]
async fn get_report(account: String, state: State<'_, AppState>) -> Result<analysis::Report, String> {
    let l = state.ledger.lock().map_err(|e| e.to_string())?;
    let acc = accounts::find(&l, &account).ok_or_else(|| format!("Unknown account '{account}'."))?;
    Ok(analysis::build_report(&l, &acc))
}

/// Make sure the reference rates the ledger (and `extra`) need are on the device.
/// The ledger is not locked while fetching.
async fn ensure_rates(
    state: &State<'_, AppState>,
    extra: std::collections::BTreeSet<(String, i32)>,
) -> Result<rates::Fetched, String> {
    let missing = {
        let l = state.ledger.lock().map_err(|e| e.to_string())?;
        let mut wanted = rates::ledger_needs(&l);
        wanted.extend(extra);
        rates::missing(&l, &wanted, ledger::current_year())
    };
    if missing.is_empty() {
        return Ok(rates::Fetched::default());
    }
    let fetched = rates::fetch(&missing, &yahoo::civil_date(market::now(), 0)).await?;
    let summary = rates::Fetched { rates: Default::default(), covered: Default::default(), ..fetched.clone() };
    state.update(&[Table::FxReference, Table::FxFetched], |l| {
        rates::store(l, fetched, now_unix());
        Ok(())
    })?;
    Ok(summary)
}

/// Fetch the ECB reference rates every account needs.
// Spec: FX-8
#[tauri::command]
async fn fetch_fx_rates(state: State<'_, AppState>) -> Result<rates::Fetched, String> {
    ensure_rates(&state, Default::default()).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PriceUpdate {
    instruments: usize,
    prices: usize,
    failures: Vec<market::Failure>,
}

/// Fetch symbols and year-end/latest prices from Yahoo Finance for every held ISIN,
/// and convert them with the ECB reference rates. Only ISINs, symbols, currency
/// codes and dates are sent. The ledger is not locked while fetching.
// Spec: PRC-1, PRC-4, PRC-7, APP-4
#[tauri::command]
async fn update_market_prices(state: State<'_, AppState>) -> Result<PriceUpdate, String> {
    let (needs, known) = {
        let l = state.ledger.lock().map_err(|e| e.to_string())?;
        (market::needs(&l), l.symbols.clone())
    };
    let client = yahoo::Client::new()?;
    let fetched = market::fetch(&client, &needs, &known, ledger::current_year(), market::now()).await;
    let mut failures = fetched.failures.clone();
    if let Err(e) = ensure_rates(&state, fetched.currency_years()).await {
        failures.push(market::Failure { isin: String::new(), name: "Exchange rates".into(), reason: e });
    }
    state.update(&[Table::Symbols, Table::MarketPrices], |l| {
        for (isin, info) in fetched.symbols.clone() {
            // Never replace a symbol the user chose.
            if !l.symbols.get(&isin).is_some_and(|s| s.manual) || info.manual {
                l.symbols.insert(isin, info);
            }
        }
        let (prices, price_failures) = market::price(&fetched, |cur, date| fx::reference_rate(&l.fx_reference, cur, date));
        failures.extend(price_failures);
        let mut n = 0;
        let instruments = prices.len();
        for (isin, years) in prices {
            n += years.len();
            l.market_prices.entry(isin).or_default().extend(years);
        }
        l.market_updated_at = Some(now_unix());
        Ok(PriceUpdate { instruments, prices: n, failures })
    })
}

/// Set (or clear, with `None`) the Yahoo symbol for an ISIN. Market prices for it
/// are dropped, so the next update fetches them for the new symbol.
// Spec: PRC-4
#[tauri::command]
fn set_symbol(isin: String, symbol: Option<String>, state: State<'_, AppState>) -> Result<(), String> {
    state.update(&[Table::Symbols, Table::MarketPrices], |l| {
        l.market_prices.remove(&isin);
        match symbol.map(|s| s.trim().to_uppercase()).filter(|s| !s.is_empty()) {
            Some(s) => {
                l.symbols.insert(isin, ledger::SymbolInfo { symbol: s, manual: true, exchange: String::new(), currency: String::new(), name: String::new() });
            }
            None => {
                l.symbols.remove(&isin);
            }
        }
        Ok(())
    })
}

// Spec: ACC-6
/// Save (or with `None`, remove) the API key for a service. It is never sent back.
// Spec: STM-3
#[tauri::command]
fn set_api_key(provider: settings::Provider, key: Option<String>, state: State<'_, AppState>) -> Result<(), String> {
    state.update_settings(|s| s.set_key(provider, key))
}

/// Choose the service that reads statements, and its model (`None` = its default).
// Spec: STM-9
#[tauri::command]
fn set_reader(provider: settings::Provider, model: Option<String>, state: State<'_, AppState>) -> Result<(), String> {
    state.update_settings(|s| {
        s.provider = provider;
        s.set_model(provider, model);
    })
}

/// Read one statement with the chosen service and propose year-end prices. Registers nothing.
// Spec: STM-1, STM-2, STM-4, STM-8
#[tauri::command]
async fn read_statement(request: Request<'_>, state: State<'_, AppState>) -> Result<statements::StatementResult, String> {
    let (file_name, bytes) = file_from_request(&request)?;
    let reader_settings = {
        let s = state.settings.lock().map_err(|e| e.to_string())?;
        settings::Settings {
            provider: s.provider,
            openrouter_api_key: s.api_key(settings::Provider::OpenRouter),
            anthropic_api_key: s.api_key(settings::Provider::Anthropic),
            openrouter_model: s.openrouter_model.clone(),
            anthropic_model: s.anthropic_model.clone(),
        }
    };
    let reading = reader::read(&reader_settings, &file_name, &bytes).await?;
    // Exchange rates for the statement's date, for values not in DKK.
    let year: Option<i32> = reading.as_of.as_deref().and_then(|d| d.get(0..4)?.parse().ok());
    let extra: std::collections::BTreeSet<(String, i32)> = reading
        .holdings
        .iter()
        .flat_map(|h| [h.market_value_currency.clone(), h.price_currency.clone()])
        .flatten()
        .map(|c| c.trim().to_uppercase())
        .filter(|c| !c.is_empty() && c != "DKK")
        .filter_map(|c| Some((c, year?)))
        .collect();
    if !extra.is_empty() {
        let _ = ensure_rates(&state, extra).await;
    }
    let l = state.ledger.lock().map_err(|e| e.to_string())?;
    Ok(statements::propose(&l, &file_name, reading))
}

/// Register the prices the user confirmed.
// Spec: STM-7
#[tauri::command]
fn register_statement_prices(confirmed: Vec<statements::Confirmed>, state: State<'_, AppState>) -> Result<usize, String> {
    state.update(&[Table::ManualPrices], |l| Ok(statements::register(l, confirmed)))
}

#[tauri::command]
fn set_depot_label(depot: String, label: Option<String>, state: State<'_, AppState>) -> Result<(), String> {
    state.update(&[Table::Depots], |l| {
        match label.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            Some(s) => l.depot_labels.insert(depot, s),
            None => l.depot_labels.remove(&depot),
        };
        Ok(())
    })
}

/// All transactions (every depot, including cancelled ones), newest first.
#[tauri::command]
fn list_transactions(state: State<'_, AppState>) -> Result<Vec<nordnet::Transaction>, String> {
    let l = state.ledger.lock().map_err(|e| e.to_string())?;
    let mut txs: Vec<_> = l.transactions.values().cloned().collect();
    txs.sort_by(|a, b| (&b.trade_date, &b.booking_date, &b.key).cmp(&(&a.trade_date, &a.booking_date, &a.key)));
    Ok(txs)
}

// Spec: ACC-1
#[tauri::command]
fn set_depot_kind(depot: String, kind: DepotKind, state: State<'_, AppState>) -> Result<(), String> {
    state.update(&[Table::Depots], |l| {
        if kind == DepotKind::default() {
            l.depot_kinds.remove(&depot);
        } else {
            l.depot_kinds.insert(depot, kind);
        }
        Ok(())
    })
}

/// `rate` is micro-DKK per unit of `currency`; `None` clears it.
// Spec: FX-1
#[tauri::command]
fn set_fx_rate(currency: String, year: i32, rate: Option<i64>, state: State<'_, AppState>) -> Result<(), String> {
    let currency = currency.to_uppercase();
    state.update(&[Table::ManualFx], |l| {
        let m = l.fx_rates.entry(currency.clone()).or_default();
        match rate {
            Some(r) if r > 0 => {
                m.insert(year, r);
            }
            _ => {
                m.remove(&year);
                if m.is_empty() {
                    l.fx_rates.remove(&currency);
                }
            }
        }
        Ok(())
    })
}

/// Acquisition cost in øre for a transfer in that has no cost in the export.
// Spec: CA-7
#[tauri::command]
fn set_transfer_cost(key: String, cost: Option<i64>, state: State<'_, AppState>) -> Result<(), String> {
    state.update(&[Table::TransferCosts], |l| {
        match cost {
            Some(c) => l.transfer_costs.insert(key, c),
            None => l.transfer_costs.remove(&key),
        };
        Ok(())
    })
}

// Spec: MOD-3
#[tauri::command]
fn set_classification(isin: String, classification: Option<Classification>, state: State<'_, AppState>) -> Result<(), String> {
    state.update(&[Table::Overrides], |l| {
        match classification {
            Some(c) => l.overrides.insert(isin, c),
            None => l.overrides.remove(&isin),
        };
        Ok(())
    })
}

/// `price` is in øre per whole unit; `None` clears it.
// Spec: PRC-9
#[tauri::command]
fn set_price(isin: String, year: i32, price: Option<i64>, state: State<'_, AppState>) -> Result<(), String> {
    state.update(&[Table::ManualPrices], |l| {
        // A price typed by hand no longer comes from a statement.
        if let Some(m) = l.price_notes.get_mut(&isin) {
            m.remove(&year);
        }
        let m = l.prices.entry(isin.clone()).or_default();
        match price {
            Some(p) => {
                m.insert(year, p);
            }
            None => {
                m.remove(&year);
                if m.is_empty() {
                    l.prices.remove(&isin);
                }
            }
        }
        Ok(())
    })
}

// Spec: LED-5
#[tauri::command]
fn clear_transactions(state: State<'_, AppState>) -> Result<(), String> {
    state.update(&[Table::Transactions, Table::Imports], |l| {
        l.transactions.clear();
        l.imports.clear();
        Ok(())
    })
}

/// Where the ledger lives. Development builds can never touch production data:
///
/// * `bun run app` uses `tauri.dev.conf.json`, whose separate identifier
///   (`dk.madsbuch.wallstreet.dev`) gives a separate OS app-data directory.
/// * In addition, every debug build (however it was started, including
///   `tauri android dev`) uses a `dev/` sub-directory, so it can never open the
///   production `ledger.json` even if run with the production identifier.
/// * `WALLSTREET_DATA_DIR` can point a debug build at a throwaway directory. It is
///   ignored in release builds.
// Spec: DEV-1
fn data_dir(app: &tauri::App) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if cfg!(debug_assertions) {
        if let Some(dir) = std::env::var_os("WALLSTREET_DATA_DIR") {
            return Ok(PathBuf::from(dir));
        }
        return Ok(app.path().app_data_dir()?.join("dev"));
    }
    Ok(app.path().app_data_dir()?)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let dir = data_dir(app)?;
            std::fs::create_dir_all(&dir)?;
            // Spec: ENG-11, ENG-12
            let db_path = dir.join(db::FILE_NAME);
            let mut conn = db::open(&db_path)?;
            if db::is_new(&mut conn)? {
                db::migrate_from_json(&mut conn, &dir)?;
            }
            let ledger = db::load(&mut conn)?;
            let settings = db::load_settings(&mut conn)?;
            app.manage(AppState {
                ledger: Mutex::new(ledger),
                db: Mutex::new(conn),
                db_path,
                settings: Mutex::new(settings),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ingest_transactions,
            ingest_positivliste,
            get_status,
            get_report,
            list_transactions,
            set_classification,
            set_price,
            set_depot_kind,
            set_depot_label,
            set_fx_rate,
            set_transfer_cost,
            update_market_prices,
            fetch_fx_rates,
            set_api_key,
            set_reader,
            read_statement,
            register_statement_prices,
            set_symbol,
            clear_transactions,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    #[test]
    fn percent_decoding() {
        assert_eq!(super::percent_decode("ABIS-liste%202025%20%C3%A6.xlsx"), "ABIS-liste 2025 æ.xlsx");
        assert_eq!(super::percent_decode("a%2"), "a%2");
    }
}

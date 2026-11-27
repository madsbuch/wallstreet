//! The app's persisted state: transactions, the positivliste, per-instrument tax
//! classification overrides and year-end prices.
//!
//! Stored as one JSON document in the app data directory and written atomically
//! (temp file, then rename). That is plenty for a personal ledger of a few thousand
//! rows, and it keeps the Android build free of native dependencies.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::nordnet::Transaction;
use crate::positivliste::Positivliste;

/// How an instrument is taxed in a frit depot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Classification {
    /// Realisationsbeskatning, aktieindkomst: listed shares, distributing funds.
    Realisation,
    /// Lagerbeskatning because of the account (aktiesparekonto, pension), not the
    /// instrument.
    Lager,
    /// Lagerbeskatning, aktieindkomst: on SKAT's positivliste.
    LagerAktie,
    /// Lagerbeskatning, kapitalindkomst: investment companies not on the list.
    LagerKapital,
}

/// What kind of account a Nordnet depot is.
///
/// * All **frit depots** form one account. They share one average-cost pool per
///   ISIN, because gennemsnitsmetoden applies across all of a person's ordinary
///   depots. Instruments are lager or realisation per their classification.
/// * **Aktiesparekonto** and the pension accounts are lagerbeskattet as a whole
///   (ASK under its own rules, pensions under PAL), so every instrument in them is
///   lager. Each such depot is its own account.
// Spec: ACC-1
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum DepotKind {
    #[default]
    Frit,
    Aktiesparekonto,
    Ratepension,
    Livrente,
    Aldersopsparing,
    /// Not shown anywhere.
    Excluded,
}

impl DepotKind {
    pub fn label(self) -> &'static str {
        match self {
            DepotKind::Frit => "Frit depot",
            DepotKind::Aktiesparekonto => "Aktiesparekonto",
            DepotKind::Ratepension => "Ratepension",
            DepotKind::Livrente => "Livrente",
            DepotKind::Aldersopsparing => "Aldersopsparing",
            DepotKind::Excluded => "Excluded",
        }
    }

    /// Whether every instrument is lagerbeskattet regardless of its type.
    pub fn all_lager(self) -> bool {
        !matches!(self, DepotKind::Frit)
    }
}

/// The market-data symbol used for an ISIN.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolInfo {
    pub symbol: String,
    #[serde(default)]
    pub exchange: String,
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub name: String,
    /// Chosen by the user rather than found by ISIN search.
    #[serde(default)]
    pub manual: bool,
}

/// A year-end (or latest, for the current year) price from market data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketPrice {
    /// øre per unit, after un-adjusting for later splits and converting to DKK.
    pub price: i64,
    /// Price in the listing currency, as traded on `date`.
    pub native: f64,
    pub currency: String,
    /// DKK per unit of `currency` on `date` (1 for DKK).
    pub fx: f64,
    /// Trading day the close is from.
    pub date: String,
    pub symbol: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRecord {
    pub file_name: String,
    pub imported_at_unix: u64,
    pub rows: usize,
    pub added: usize,
    pub updated: usize,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Ledger {
    pub version: u32,
    /// Keyed by `Transaction::key`, so re-importing overlapping exports is idempotent.
    pub transactions: BTreeMap<String, Transaction>,
    pub imports: Vec<ImportRecord>,
    pub positivliste: Option<Positivliste>,
    /// ISIN → classification chosen by the user.
    pub overrides: BTreeMap<String, Classification>,
    /// ISIN → year → price in øre per whole unit at 31 December (or "now" for the
    /// current year).
    pub prices: BTreeMap<String, BTreeMap<i32, i64>>,
    /// Depot number → kind. Missing means `Frit`.
    pub depot_kinds: BTreeMap<String, DepotKind>,
    /// Depot number → user-chosen name.
    pub depot_labels: BTreeMap<String, String>,
    /// Currency → year → DKK per unit of currency, in micro-DKK. A manual fallback
    /// for amounts settled in another currency when the ledger has no
    /// currency-exchange rows to derive a rate from.
    pub fx_rates: BTreeMap<String, BTreeMap<i32, i64>>,
    /// Transaction key → acquisition cost in øre, for securities transferred in
    /// without a cost in the export.
    pub transfer_costs: BTreeMap<String, i64>,
    /// ISIN → market-data symbol.
    pub symbols: BTreeMap<String, SymbolInfo>,
    /// ISIN → year → market price. Manual `prices` take precedence.
    pub market_prices: BTreeMap<String, BTreeMap<i32, MarketPrice>>,
    pub market_updated_at: Option<u64>,
    /// ECB reference rates: currency → date → micro-DKK per unit.
    pub fx_reference: BTreeMap<String, BTreeMap<String, i64>>,
    /// Currency → year → when its reference rates were last fetched (Unix time).
    pub fx_fetched: BTreeMap<String, BTreeMap<i32, u64>>,
}

pub const LEDGER_VERSION: u32 = 1;

#[derive(Debug, Default, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeStats {
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
}

impl Ledger {
    pub fn load(path: &Path) -> Result<Ledger, String> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("Could not read the ledger at {}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok(Ledger { version: LEDGER_VERSION, ..Default::default() })
            }
            Err(e) => Err(e.to_string()),
        }
    }

    // Spec: APP-3
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let tmp: PathBuf = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    /// Insert or update transactions by key. A newer export of the same row (for
    /// example one that has since been cancelled) replaces the stored row.
    // Spec: LED-2
    pub fn merge(&mut self, txs: Vec<Transaction>) -> MergeStats {
        let mut s = MergeStats::default();
        for t in txs {
            match self.transactions.get(&t.key) {
                None => s.added += 1,
                Some(old) if *old == t => s.unchanged += 1,
                Some(_) => s.updated += 1,
            }
            self.transactions.insert(t.key.clone(), t);
        }
        s
    }

    pub fn depot_kind(&self, depot: &str) -> DepotKind {
        self.depot_kinds.get(depot).copied().unwrap_or_default()
    }

    pub fn depots(&self) -> Vec<String> {
        let mut d: Vec<String> = self.transactions.values().map(|t| t.depot.clone()).collect();
        d.sort();
        d.dedup();
        d
    }
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Current calendar year (UTC), computed from the Unix time with the civil-from-days
/// algorithm, to avoid pulling in a date library.
pub fn current_year() -> i32 {
    let days = (now_unix() / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + if month <= 2 { 1 } else { 0 }) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn year_is_plausible() {
        let y = current_year();
        assert!((2025..2100).contains(&y), "{y}");
    }
}

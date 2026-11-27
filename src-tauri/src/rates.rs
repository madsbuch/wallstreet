//! Keeping the ECB reference rates the ledger and market prices need on the
//! device. The ledger mutex is never held while fetching: callers work out what
//! is missing, fetch, then store.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::ecb;
use crate::fx::is_dkk_currency;
use crate::ledger::{DepotKind, Ledger};
use crate::nordnet::{is_holding_movement, TxKind};

/// (currency, year) pairs with amounts in that currency, in every account.
pub fn ledger_needs(ledger: &Ledger) -> BTreeSet<(String, i32)> {
    ledger
        .transactions
        .values()
        .filter(|t| !t.cancelled && t.amount != 0 && !is_dkk_currency(&t.currency))
        .filter(|t| ledger.depot_kind(&t.depot) != DepotKind::Excluded)
        .filter(|t| matches!(t.kind, TxKind::Buy | TxKind::Sell | TxKind::Dividend | TxKind::Tax) || is_holding_movement(t))
        .filter_map(|t| Some((t.currency.to_uppercase(), t.year()?)))
        .collect()
}

/// What to fetch: years that are over and were never fetched, and the current
/// year every time.
// Spec: FX-9
pub fn missing(ledger: &Ledger, wanted: &BTreeSet<(String, i32)>, current_year: i32) -> BTreeSet<(String, i32)> {
    wanted
        .iter()
        .filter(|(cur, year)| {
            *year >= current_year || !ledger.fx_fetched.get(cur).is_some_and(|m| m.contains_key(year))
        })
        .cloned()
        .collect()
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fetched {
    #[serde(skip)]
    pub rates: BTreeMap<String, BTreeMap<String, i64>>,
    #[serde(skip)]
    pub covered: BTreeSet<(String, i32)>,
    pub currencies: Vec<String>,
    pub days: usize,
}

/// One request for every missing currency and year. The period starts in late
/// December of the year before, so 1 January can use the last rate of the year.
// Spec: FX-8, FX-10
pub async fn fetch(missing: &BTreeSet<(String, i32)>, today: &str) -> Result<Fetched, String> {
    if missing.is_empty() {
        return Ok(Fetched::default());
    }
    let currencies: Vec<String> = missing.iter().map(|(c, _)| c.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let first = missing.iter().map(|(_, y)| *y).min().unwrap_or(0);
    let last = missing.iter().map(|(_, y)| *y).max().unwrap_or(0);
    let from = format!("{}-12-20", first - 1);
    let to = std::cmp::min(format!("{last}-12-31"), today.to_string());
    let obs = ecb::Client::new()?.fetch(&currencies, &from, &to).await?;
    let rates = ecb::dkk_rates(&obs);
    let days = rates.values().map(|m| m.len()).sum();
    Ok(Fetched { rates, covered: missing.clone(), currencies, days })
}

/// Keep fetched rates, and remember which currency-years were fetched.
pub fn store(ledger: &mut Ledger, fetched: Fetched, now: u64) {
    for (cur, days) in fetched.rates {
        ledger.fx_reference.entry(cur).or_default().extend(days);
    }
    for (cur, year) in fetched.covered {
        ledger.fx_fetched.entry(cur).or_default().insert(year, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spec: FX-9
    #[test]
    fn past_years_are_fetched_once_and_the_current_year_always() {
        let mut l = Ledger::default();
        l.fx_fetched.insert("EUR".into(), BTreeMap::from([(2024, 1), (2026, 1)]));
        let wanted = BTreeSet::from([("EUR".to_string(), 2024), ("EUR".into(), 2025), ("EUR".into(), 2026)]);
        let m = missing(&l, &wanted, 2026);
        assert_eq!(m, BTreeSet::from([("EUR".to_string(), 2025), ("EUR".into(), 2026)]));
    }
}

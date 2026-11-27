//! Converting amounts settled in foreign currency to DKK.
//!
//! Most rows are settled in DKK, because Nordnet converts at trade time. For rows
//! settled from a currency account, the rate comes from, in order:
//!
//! 1. a manual rate the user entered for that currency and year;
//! 2. the ECB reference rate of the date, or of the closest earlier day that has
//!    one (fetched by the app, see `ecb` and `ensure_reference_rates`);
//! 3. a rate implied by the ledger's own currency-exchange rows: a DKK leg and a
//!    foreign leg on the same day in the same depot. The closest exchange on or
//!    before the date is used, otherwise the closest one after.
//!
//! If none exists, the amount can't be converted and the caller flags it.

use std::collections::{BTreeMap, HashMap};

use crate::ledger::Ledger;
use crate::nordnet::{Transaction, TxKind};

/// Rates are micro-DKK per unit of foreign currency.
pub const RATE_SCALE: i128 = 1_000_000;

fn is_fx_row(t: &Transaction) -> bool {
    let ty = t.raw_type.to_uppercase();
    t.isin.is_empty()
        && !matches!(t.kind, TxKind::Buy | TxKind::Sell | TxKind::Dividend | TxKind::Tax)
        && (ty.contains("VALUTA") || ty.contains("VEKSL") || ty.contains("CURRENCY") || ty.contains("FX"))
}

fn is_dkk(c: &str) -> bool {
    c.is_empty() || c.eq_ignore_ascii_case("DKK")
}

/// Round half away from zero.
// Spec: FX-5
fn mul_rate(amount: i64, rate: i64) -> i64 {
    let p = amount as i128 * rate as i128;
    let half = RATE_SCALE / 2;
    let q = if p >= 0 { (p + half) / RATE_SCALE } else { (p - half) / RATE_SCALE };
    q.clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

/// How far back the "closest earlier day" with a reference rate may be: covers
/// weekends and holidays, but not a year whose rates were never fetched.
const REFERENCE_LOOKBACK_DAYS: i64 = 10;

pub struct Fx<'a> {
    /// Currency → sorted (date, rate).
    implied: HashMap<String, Vec<(String, i64)>>,
    manual: &'a BTreeMap<String, BTreeMap<i32, i64>>,
    reference: &'a BTreeMap<String, BTreeMap<String, i64>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Dkk,
    Manual,
    Reference,
    Ledger,
}

/// Days since 1970-01-01 for `YYYY-MM-DD`.
fn day_number(date: &str) -> Option<i64> {
    let y: i64 = date.get(0..4)?.parse().ok()?;
    let m: i64 = date.get(5..7)?.parse().ok()?;
    let d: i64 = date.get(8..10)?.parse().ok()?;
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// The reference rate for `currency` on `date`, or the closest earlier day that
/// has one, within `REFERENCE_LOOKBACK_DAYS`.
// Spec: FX-6
pub fn reference_rate(reference: &BTreeMap<String, BTreeMap<String, i64>>, currency: &str, date: &str) -> Option<i64> {
    let series = reference.get(&currency.to_uppercase())?;
    let (d, r) = series.range(..=date.to_string()).next_back()?;
    (day_number(date)? - day_number(d)? <= REFERENCE_LOOKBACK_DAYS).then_some(*r)
}

impl<'a> Fx<'a> {
    // Spec: FX-3
    pub fn from_ledger(ledger: &'a Ledger) -> Fx<'a> {
        // Pair legs per depot and day. If a day has several exchanges, fall back to
        // pairing by verification number.
        let mut groups: BTreeMap<(String, String), Vec<&Transaction>> = BTreeMap::new();
        for t in ledger.transactions.values().filter(|t| !t.cancelled && is_fx_row(t)) {
            groups.entry((t.depot.clone(), t.trade_date.clone())).or_default().push(t);
        }
        let mut implied: HashMap<String, Vec<(String, i64)>> = HashMap::new();
        for ((_, date), rows) in groups {
            let mut pairs = Vec::new();
            match pair(&rows) {
                Some(p) => pairs.push(p),
                None => {
                    let mut by_ver: BTreeMap<&str, Vec<&Transaction>> = BTreeMap::new();
                    for t in &rows {
                        by_ver.entry(t.verification.as_str()).or_default().push(t);
                    }
                    pairs.extend(by_ver.values().filter_map(|g| pair(g)));
                }
            }
            for (cur, rate) in pairs {
                implied.entry(cur).or_default().push((date.clone(), rate));
            }
        }
        for v in implied.values_mut() {
            v.sort();
        }
        Fx { implied, manual: &ledger.fx_rates, reference: &ledger.fx_reference }
    }

    /// The rate for `currency` on `date`, and where it came from.
    // Spec: FX-1, FX-6, FX-2
    pub fn rate(&self, currency: &str, date: &str) -> Option<(i64, Source)> {
        let cur = currency.to_uppercase();
        let year: i32 = date.get(0..4)?.parse().ok()?;
        if let Some(r) = self.manual.get(&cur).and_then(|m| m.get(&year)) {
            return Some((*r, Source::Manual));
        }
        if let Some(r) = reference_rate(self.reference, &cur, date) {
            return Some((r, Source::Reference));
        }
        let rates = self.implied.get(&cur)?;
        let before = rates.iter().rev().find(|(d, _)| d.as_str() <= date);
        let after = rates.iter().find(|(d, _)| d.as_str() > date);
        before.or(after).map(|(_, r)| (*r, Source::Ledger))
    }

    /// Convert `amount` (minor units of `currency`) to øre. `None` if no rate is
    /// known.
    pub fn to_dkk(&self, amount: i64, currency: &str, date: &str) -> Option<(i64, Source)> {
        if is_dkk(currency) {
            return Some((amount, Source::Dkk));
        }
        self.rate(currency, date).map(|(r, s)| (mul_rate(amount, r), s))
    }

    /// Mean reference rate for a currency in a year, for display.
    pub fn reference_mean(&self, currency: &str, year: i32) -> Option<i64> {
        let prefix = format!("{year}-");
        let rs: Vec<i64> = self
            .reference
            .get(&currency.to_uppercase())?
            .iter()
            .filter(|(d, _)| d.starts_with(&prefix))
            .map(|(_, r)| *r)
            .collect();
        (!rs.is_empty()).then(|| rs.iter().sum::<i64>() / rs.len() as i64)
    }

    /// Mean ledger-implied rate for a currency in a year, for display.
    pub fn implied_mean(&self, currency: &str, year: i32) -> Option<i64> {
        let prefix = format!("{year}-");
        let rs: Vec<i64> = self
            .implied
            .get(&currency.to_uppercase())?
            .iter()
            .filter(|(d, _)| d.starts_with(&prefix))
            .map(|(_, r)| *r)
            .collect();
        (!rs.is_empty()).then(|| rs.iter().sum::<i64>() / rs.len() as i64)
    }
}

/// One DKK leg and one foreign leg with opposite signs → (currency, rate).
fn pair(rows: &[&Transaction]) -> Option<(String, i64)> {
    let dkk: Vec<_> = rows.iter().filter(|t| is_dkk(&t.currency)).collect();
    let foreign: Vec<_> = rows.iter().filter(|t| !is_dkk(&t.currency)).collect();
    let ([d], [f]) = (dkk.as_slice(), foreign.as_slice()) else { return None };
    if d.amount == 0 || f.amount == 0 || d.amount.signum() == f.amount.signum() {
        return None;
    }
    let rate = (d.amount.unsigned_abs() as i128 * RATE_SCALE / f.amount.unsigned_abs() as i128) as i64;
    Some((f.currency.to_uppercase(), rate))
}

pub fn is_dkk_currency(c: &str) -> bool {
    is_dkk(c)
}

pub fn is_fx_transaction(t: &Transaction) -> bool {
    is_fx_row(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spec: FX-5
    #[test]
    fn rounding() {
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert_eq!(day_number("2024-03-01").unwrap() - day_number("2024-02-28").unwrap(), 2);
        assert_eq!(mul_rate(10_000, 6_895_000), 68_950);
        assert_eq!(mul_rate(-1, 6_500_000), -7);
        assert_eq!(mul_rate(1, 6_400_000), 6);
    }
}

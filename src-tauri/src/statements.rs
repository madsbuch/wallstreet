//! From what Claude read on a statement to proposed year-end prices. Deterministic:
//! the model only reads; matching, conversion and every check happen here, and the
//! user confirms before anything is registered.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::accounts;
use crate::analysis::{self, PriceSource};
use crate::reader::{ReadHolding, Reading};
use crate::fx;
use crate::ledger::{DepotKind, Ledger};
use crate::model::QTY_SCALE;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MatchedBy {
    Isin,
    Name,
    None,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    /// As printed on the statement.
    pub name: String,
    pub isin: Option<String>,
    pub matched_by: MatchedBy,
    /// The ledger's ISIN and name for the holding, when matched.
    pub ledger_isin: Option<String>,
    pub ledger_name: Option<String>,
    pub units: Option<f64>,
    /// Units the ledger holds at the year end, in micro-units, across accounts.
    pub ledger_units: Option<i64>,
    pub units_differ: bool,
    /// Proposed price per unit in øre.
    pub price: Option<i64>,
    /// How the price was worked out, for the user to check.
    pub basis: String,
    /// The price in use for that year now, and where it came from.
    pub current: Option<i64>,
    pub current_source: Option<PriceSource>,
    /// Why nothing is proposed, or what to check.
    pub problem: Option<String>,
    /// Ticked by default: matched by ISIN, a price, nothing to check.
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatementResult {
    pub file_name: String,
    pub as_of: Option<String>,
    /// The year whose year-end prices this statement gives, if it is dated at one.
    pub year: Option<i32>,
    pub document_kind: String,
    pub account: Option<String>,
    pub notes: String,
    pub problem: Option<String>,
    pub proposals: Vec<Proposal>,
}

/// The year a statement dated between 24 and 31 December values.
// Spec: STM-5
pub fn year_end(as_of: &str) -> Option<i32> {
    let (y, rest) = as_of.split_once('-')?;
    let (m, d) = rest.split_once('-')?;
    let day: u32 = d.get(0..2)?.parse().ok()?;
    (m == "12" && (24..=31).contains(&day)).then(|| y.parse().ok()).flatten()
}

fn norm_name(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

fn clean_isin(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_uppercase()
}

fn kr(v: f64) -> String {
    format!("{v:.4}").trim_end_matches('0').trim_end_matches('.').replace('.', ",")
}

/// Units held at the end of `year` per ISIN, summed over every account.
fn held_at(ledger: &Ledger, year: i32) -> BTreeMap<String, i64> {
    let mut held = BTreeMap::new();
    for a in accounts::accounts(ledger) {
        for i in analysis::build_report(ledger, &a).instruments {
            if let Some(y) = i.years.iter().find(|y| y.year == year) {
                *held.entry(i.isin.clone()).or_insert(0) += y.qty;
            }
        }
    }
    held
}

/// ISIN → the name the ledger uses, for every security in a non-excluded depot.
fn ledger_names(ledger: &Ledger) -> BTreeMap<String, String> {
    let mut names = BTreeMap::new();
    for t in ledger.transactions.values() {
        if !t.isin.is_empty() && ledger.depot_kind(&t.depot) != DepotKind::Excluded {
            names.insert(t.isin.clone(), t.name.clone());
        }
    }
    names
}

// Spec: STM-4, STM-5, STM-6
pub fn propose(ledger: &Ledger, file_name: &str, reading: Reading) -> StatementResult {
    let year = reading.as_of.as_deref().and_then(year_end);
    let problem = match (&reading.as_of, year) {
        (None, _) => Some("The statement shows no valuation date, so it gives no year-end prices.".to_string()),
        (Some(d), None) => Some(format!("The statement is dated {d}, not at a year end, so it gives no year-end prices.")),
        _ => None,
    };
    let names = ledger_names(ledger);
    let held = year.map(|y| held_at(ledger, y)).unwrap_or_default();
    let proposals = reading
        .holdings
        .iter()
        .map(|h| propose_one(ledger, &names, &held, reading.as_of.as_deref(), year, h))
        .collect();
    StatementResult {
        file_name: file_name.to_string(),
        as_of: reading.as_of,
        year,
        document_kind: reading.document_kind,
        account: reading.account,
        notes: reading.notes,
        problem,
        proposals,
    }
}

fn propose_one(
    ledger: &Ledger,
    names: &BTreeMap<String, String>,
    held: &BTreeMap<String, i64>,
    as_of: Option<&str>,
    year: Option<i32>,
    h: &ReadHolding,
) -> Proposal {
    let isin = h.isin.as_deref().map(clean_isin).filter(|i| !i.is_empty());
    let (matched_by, ledger_isin) = match &isin {
        Some(i) if names.contains_key(i) => (MatchedBy::Isin, Some(i.clone())),
        Some(_) => (MatchedBy::None, None),
        None => match names.iter().find(|(_, n)| norm_name(n) == norm_name(&h.name)) {
            Some((i, _)) => (MatchedBy::Name, Some(i.clone())),
            None => (MatchedBy::None, None),
        },
    };
    let ledger_name = ledger_isin.as_ref().and_then(|i| names.get(i).cloned());
    let ledger_units = ledger_isin.as_ref().and_then(|i| held.get(i).copied());
    let units_differ = match (h.units, ledger_units) {
        (Some(u), Some(l)) => ((u * QTY_SCALE as f64).round() as i64 - l).abs() > 0,
        _ => false,
    };

    // Price per unit in its currency: market value / units, else the printed price.
    let per_unit = match (h.market_value, h.units) {
        (Some(v), Some(u)) if u > 0.0 => Some((v / u, h.market_value_currency.clone(), format!("market value {} / {} units", kr(v), kr(u)))),
        _ => h.price.map(|p| (p, h.price_currency.clone(), format!("price {}", kr(p)))),
    };
    let mut problem = None;
    let mut price = None;
    let mut basis = String::new();
    if let Some((value, currency, how)) = per_unit {
        let cur = currency.map(|c| c.trim().to_uppercase()).filter(|c| !c.is_empty());
        match cur.as_deref() {
            Some("DKK") => {
                price = Some((value * 100.0).round() as i64);
                basis = format!("{how} DKK");
            }
            Some(c) => match as_of.and_then(|d| fx::reference_rate(&ledger.fx_reference, c, d)) {
                Some(rate) => {
                    let r = rate as f64 / 1_000_000.0;
                    price = Some((value * r * 100.0).round() as i64);
                    basis = format!("{how} {c} × {} DKK/{c}", kr(r));
                }
                None => problem = Some(format!("No {c}/DKK exchange rate for the statement's date. Fetch exchange rates under Data and read it again.")),
            },
            None => {
                price = Some((value * 100.0).round() as i64);
                basis = format!("{how}, currency not printed: taken as DKK");
                problem = Some("The statement doesn't print the currency; the price is taken as DKK. Check it.".into());
            }
        }
    } else {
        problem = Some("The statement shows neither a market value with units nor a price.".into());
    }
    if matched_by == MatchedBy::None && problem.is_none() {
        problem = Some("The ledger has no such holding.".into());
    }
    if year.is_some() && matched_by != MatchedBy::None && ledger_units == Some(0) && problem.is_none() {
        problem = Some("The ledger holds none of it at this year end.".into());
    }

    let (current, current_source) = match (&ledger_isin, year) {
        (Some(i), Some(y)) => match ledger.prices.get(i).and_then(|m| m.get(&y)) {
            Some(p) => (Some(*p), Some(PriceSource::Manual)),
            None => match ledger.market_prices.get(i).and_then(|m| m.get(&y)) {
                Some(p) => (Some(p.price), Some(PriceSource::Market)),
                None => (None, None),
            },
        },
        _ => (None, None),
    };
    let selected = year.is_some()
        && matched_by == MatchedBy::Isin
        && price.is_some()
        && problem.is_none()
        && !units_differ
        && !(current_source == Some(PriceSource::Manual) && current == price);

    Proposal {
        name: h.name.clone(),
        isin,
        matched_by,
        ledger_isin,
        ledger_name,
        units: h.units,
        ledger_units,
        units_differ,
        price,
        basis,
        current,
        current_source,
        problem,
        selected,
    }
}

/// A price the user confirmed.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Confirmed {
    pub isin: String,
    pub year: i32,
    pub price: i64,
    pub note: String,
}

/// Register confirmed prices as manual prices, each noting its statement.
// Spec: STM-7
pub fn register(ledger: &mut Ledger, confirmed: Vec<Confirmed>) -> usize {
    let n = confirmed.len();
    for c in confirmed {
        ledger.prices.entry(c.isin.clone()).or_default().insert(c.year, c.price);
        ledger.price_notes.entry(c.isin).or_default().insert(c.year, c.note);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nordnet::{Transaction, TxKind};

    fn buy(id: &str, date: &str, isin: &str, name: &str, units: i64) -> Transaction {
        Transaction {
            key: format!("D:{id}"),
            nordnet_id: id.into(),
            depot: "D".into(),
            trade_date: date.into(),
            booking_date: date.into(),
            kind: TxKind::Buy,
            raw_type: "KØBT".into(),
            name: name.into(),
            isin: isin.into(),
            instrument_type: String::new(),
            qty: units * 1_000_000,
            qty_signed: units * 1_000_000,
            total_qty: None,
            purchase_value: None,
            verification: String::new(),
            amount: -100_000,
            currency: "DKK".into(),
            fees: 0,
            cancelled: false,
            text: String::new(),
        }
    }

    fn holding(name: &str, isin: Option<&str>, units: f64, value: f64, cur: &str) -> ReadHolding {
        ReadHolding {
            name: name.into(),
            isin: isin.map(String::from),
            units: Some(units),
            price: None,
            price_currency: None,
            market_value: Some(value),
            market_value_currency: Some(cur.into()),
        }
    }

    fn reading(as_of: &str, holdings: Vec<ReadHolding>) -> Reading {
        Reading { as_of: Some(as_of.into()), document_kind: "Årsopgørelse".into(), account: None, holdings, notes: String::new() }
    }

    // Spec: STM-5
    #[test]
    fn only_late_december_is_a_year_end() {
        assert_eq!(year_end("2022-12-30"), Some(2022));
        assert_eq!(year_end("2022-12-24"), Some(2022));
        assert_eq!(year_end("2022-12-23"), None);
        assert_eq!(year_end("2023-01-02"), None);
    }

    // Spec: STM-4, STM-6
    #[test]
    fn proposes_dkk_prices_by_isin_and_flags_the_rest() {
        let mut l = Ledger::default();
        l.merge(vec![
            buy("1", "2022-03-01", "LU1781541179", "Amundi MSCI World V UCITS ETF Acc", 40),
            buy("2", "2022-03-01", "DK0000000001", "Some Fund KL", 10),
        ]);
        l.fx_reference.insert("EUR".into(), BTreeMap::from([("2022-12-30".to_string(), 7_436_500)]));
        let r = propose(
            &l,
            "aarsopgoerelse-2022.pdf",
            reading("2022-12-31", vec![
                holding("Amundi MSCI World V", Some("LU 1781541179"), 40.0, 12_345.6, "DKK"),
                holding("Some Fund KL", None, 12.0, 1_200.0, "EUR"),
                holding("Unknown Corp", Some("US0000000000"), 1.0, 10.0, "DKK"),
            ]),
        );
        assert_eq!(r.year, Some(2022));
        let [amundi, fund, unknown] = &r.proposals[..] else { panic!() };
        // 12 345,60 / 40 = 308,64 DKK
        assert_eq!((amundi.matched_by, amundi.price, amundi.selected), (MatchedBy::Isin, Some(30_864), true));
        // Matched by name, EUR converted at Friday's rate (Saturday 31 Dec), units differ: not pre-selected.
        assert_eq!(fund.matched_by, MatchedBy::Name);
        assert_eq!(fund.price, Some(74_365));
        assert!(fund.units_differ && !fund.selected);
        assert_eq!(unknown.matched_by, MatchedBy::None);
        assert!(unknown.problem.is_some() && !unknown.selected);
    }

    // Spec: STM-5
    #[test]
    fn a_statement_not_at_a_year_end_proposes_nothing() {
        let mut l = Ledger::default();
        l.merge(vec![buy("1", "2022-03-01", "LU1781541179", "Amundi", 40)]);
        let r = propose(&l, "x.pdf", reading("2022-06-30", vec![holding("Amundi", Some("LU1781541179"), 40.0, 100.0, "DKK")]));
        assert_eq!(r.year, None);
        assert!(r.problem.is_some());
        assert!(r.proposals.iter().all(|p| !p.selected));
    }

    // Spec: STM-7
    #[test]
    fn registered_prices_are_manual_and_note_their_statement() {
        let mut l = Ledger::default();
        let n = register(&mut l, vec![Confirmed { isin: "X".into(), year: 2022, price: 30_864, note: "From a.pdf".into() }]);
        assert_eq!(n, 1);
        assert_eq!(l.prices["X"][&2022], 30_864);
        assert_eq!(l.price_notes["X"][&2022], "From a.pdf");
    }
}

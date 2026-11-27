//! Market prices from Yahoo Finance: year-end closes (31 December) and the latest
//! price for the current year, in DKK per unit.
//!
//! * **Symbol**: the ISIN is searched on Yahoo and the listing picked by where
//!   Nordnet trades it. Danish ISINs → Copenhagen, US → NYSE/Nasdaq, other ETFs →
//!   Xetra first, then other EU venues. The user can override the symbol.
//! * **Year-end close**: the last close on or before 31 December of that year.
//!   Yahoo's history is split-adjusted, so it is *un*-adjusted with the split events
//!   after that date, to match the actual units held then.
//! * **DKK**: converted at Yahoo's `XXXDKK=X` close on (or before) the same day.
//!   Minor-unit quotes (GBp) are scaled to the major unit.
//!
//! Manual prices always take precedence (see `analysis`).

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::ledger::{DepotKind, Ledger, MarketPrice, SymbolInfo};
use crate::nordnet::{is_holding_movement, TxKind};
use crate::yahoo::{Chart, Client, Quote};

/// Preferred Yahoo exchange codes for an ISIN, most preferred first.
pub fn preferred_exchanges(isin: &str) -> &'static [&'static str] {
    match isin.get(0..2).unwrap_or("") {
        "DK" => &["CPH"],
        "US" => &["NMS", "NYQ", "NGM", "NCM", "ASE", "PCX", "BTS"],
        "SE" => &["STO"],
        "NO" => &["OSL"],
        "FI" => &["HEL"],
        "DE" => &["GER", "FRA"],
        "NL" => &["AMS"],
        "FR" => &["PAR"],
        _ => &["GER", "FRA", "STU", "MUN", "AMS", "PAR", "MIL", "LSE", "EBS"],
    }
}

/// Rank of an exchange for an ISIN: 0 is best, `None` if not preferred at all.
fn rank(isin: &str, exchange: &str) -> Option<usize> {
    preferred_exchanges(isin).iter().position(|e| *e == exchange)
}

/// Pick the listing to use from ISIN search results.
pub fn pick_symbol<'a>(isin: &str, quotes: &'a [Quote]) -> Option<&'a Quote> {
    quotes
        .iter()
        .filter_map(|q| rank(isin, &q.exchange).map(|r| (r, q)))
        .min_by_key(|(r, _)| *r)
        .map(|(_, q)| q)
        .or_else(|| quotes.first())
}

fn norm(s: &str) -> String {
    s.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Yahoo's ISIN search often lists only some venues (e.g. only London for an
/// iShares ETF that Nordnet trades on Xetra). If the ISIN pick is not on the
/// first-choice exchange, look among the results of a search by the fund's exact
/// name. A listing there counts only if its name is identical, so a different
/// share class (Acc vs. Dist) can't slip in.
pub fn improve_by_name<'a>(isin: &str, current: &'a Quote, by_name: &'a [Quote]) -> &'a Quote {
    let name = norm(&current.name());
    let current_rank = rank(isin, &current.exchange).unwrap_or(usize::MAX);
    by_name
        .iter()
        .filter(|q| !name.is_empty() && norm(&q.name()) == name)
        .filter_map(|q| rank(isin, &q.exchange).map(|r| (r, q)))
        .filter(|(r, _)| *r < current_rank)
        .min_by_key(|(r, _)| *r)
        .map(|(_, q)| q)
        .unwrap_or(current)
}

/// Product of split ratios taking effect after `date`. A split-adjusted close from
/// `date` times this factor gives the close as actually traded then.
pub fn split_factor_after(chart: &Chart, date: &str) -> f64 {
    chart.splits.iter().filter(|s| s.date.as_str() > date).map(|s| s.ratio).product()
}

/// The last close on or before `date` within the same year, un-adjusted for later
/// splits.
pub fn close_at_year_end(chart: &Chart, year: i32) -> Option<(String, f64)> {
    let end = format!("{year}-12-31");
    let prefix = format!("{year}-");
    chart
        .bars
        .iter()
        .rev()
        .find(|b| b.date.as_str() <= end.as_str() && b.date.starts_with(&prefix))
        .map(|b| (b.date.clone(), b.close * split_factor_after(chart, &b.date)))
}

/// Last FX close on or before `date`.
pub fn fx_on(chart: &Chart, date: &str) -> Option<f64> {
    chart.bars.iter().rev().find(|b| b.date.as_str() <= date).map(|b| b.close)
}

/// Yahoo quotes some listings in minor units (GBp = pence).
pub fn major_currency(c: &str) -> (String, f64) {
    match c {
        "GBp" | "GBX" => ("GBP".into(), 100.0),
        "ZAc" => ("ZAR".into(), 100.0),
        "ILA" => ("ILS".into(), 100.0),
        other => (other.to_uppercase(), 1.0),
    }
}

fn to_ore(native: f64, fx: f64) -> i64 {
    (native * fx * 100.0).round() as i64
}

/// An ISIN the app needs prices for, from its first trade year on.
#[derive(Debug, Clone)]
pub struct Need {
    pub isin: String,
    pub name: String,
    pub first_year: i32,
}

/// Every ISIN held in any account (excluded depots aside).
pub fn needs(ledger: &Ledger) -> Vec<Need> {
    let mut m: BTreeMap<String, Need> = BTreeMap::new();
    for t in ledger.transactions.values() {
        if t.cancelled || t.isin.is_empty() || ledger.depot_kind(&t.depot) == DepotKind::Excluded {
            continue;
        }
        if !(matches!(t.kind, TxKind::Buy | TxKind::Sell) || is_holding_movement(t)) {
            continue;
        }
        let Some(y) = t.year() else { continue };
        let n = m.entry(t.isin.clone()).or_insert(Need { isin: t.isin.clone(), name: t.name.clone(), first_year: y });
        n.first_year = n.first_year.min(y);
        if !t.name.is_empty() {
            n.name = t.name.clone();
        }
    }
    m.into_values().collect()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    pub isin: String,
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub symbols: BTreeMap<String, SymbolInfo>,
    pub prices: BTreeMap<String, BTreeMap<i32, MarketPrice>>,
    pub failures: Vec<Failure>,
}

fn jan1(year: i32) -> i64 {
    // Days from 1970-01-01 to Jan 1 of `year` (proleptic Gregorian).
    let y = year as i64 - 1;
    let days = 365 * (y - 1969) + (y / 4 - 1969 / 4) - (y / 100 - 1969 / 100) + (y / 400 - 1969 / 400);
    days * 86_400
}

/// Fetch symbols and prices for `needs`. `known` holds existing symbols: manual
/// ones are always kept, and found ones are reused to save a search.
pub async fn update(client: &Client, needs: &[Need], known: &BTreeMap<String, SymbolInfo>, current_year: i32, now: i64) -> Outcome {
    let mut out = Outcome::default();
    let mut charts: Vec<(Need, SymbolInfo, Chart)> = Vec::new();

    for n in needs {
        let fail = |reason: String| Failure { isin: n.isin.clone(), name: n.name.clone(), reason };
        // Symbols the user chose are kept; found ones are looked up again, so a
        // better listing is picked up when Yahoo's search improves.
        let info = match known.get(&n.isin).filter(|s| s.manual) {
            Some(s) => s.clone(),
            None => match client.search(&n.isin).await {
                Ok(quotes) => match pick_symbol(&n.isin, &quotes) {
                    Some(first) => {
                        let mut q = first.clone();
                        if rank(&n.isin, &q.exchange) != Some(0) && !q.name().is_empty() {
                            if let Ok(by_name) = client.search(&q.name()).await {
                                q = improve_by_name(&n.isin, &q, &by_name).clone();
                            }
                        }
                        SymbolInfo {
                            symbol: q.symbol.clone(),
                            exchange: if q.exch_disp.is_empty() { q.exchange.clone() } else { q.exch_disp.clone() },
                            currency: String::new(),
                            name: q.name(),
                            manual: false,
                        }
                    }
                    None => {
                        out.failures.push(fail("Not found on Yahoo Finance by ISIN. Set the symbol by hand.".into()));
                        continue;
                    }
                },
                Err(e) => {
                    out.failures.push(fail(e));
                    continue;
                }
            },
        };
        let from = jan1(n.first_year) - 15 * 86_400;
        match client.chart(&info.symbol, from, now + 86_400).await {
            Ok(chart) => {
                let mut info = info;
                info.currency = chart.currency.clone();
                out.symbols.insert(n.isin.clone(), info.clone());
                charts.push((n.clone(), info, chart));
            }
            Err(e) => {
                out.symbols.insert(n.isin.clone(), info.clone());
                out.failures.push(fail(format!("{}: {e}", info.symbol)));
            }
        }
    }

    // FX series per currency, covering the earliest year needed.
    let currencies: BTreeSet<String> =
        charts.iter().map(|(_, _, c)| major_currency(&c.currency).0).filter(|c| c != "DKK" && !c.is_empty()).collect();
    let earliest = charts.iter().map(|(n, _, _)| n.first_year).min().unwrap_or(current_year);
    let mut fx: BTreeMap<String, Chart> = BTreeMap::new();
    for cur in currencies {
        match client.chart(&format!("{cur}DKK=X"), jan1(earliest) - 15 * 86_400, now + 86_400).await {
            Ok(c) => {
                fx.insert(cur, c);
            }
            Err(e) => out.failures.push(Failure { isin: String::new(), name: format!("{cur}/DKK"), reason: e }),
        }
    }

    for (n, info, chart) in charts {
        let (cur, divisor) = major_currency(&chart.currency);
        let rate = |date: &str| -> Option<f64> {
            if cur == "DKK" {
                Some(1.0)
            } else {
                fx.get(&cur).and_then(|c| fx_on(c, date))
            }
        };
        let mut years = BTreeMap::new();
        for y in n.first_year..current_year {
            if let Some((date, close)) = close_at_year_end(&chart, y) {
                if let Some(r) = rate(&date) {
                    let native = close / divisor;
                    years.insert(y, MarketPrice { price: to_ore(native, r), native, currency: cur.clone(), fx: r, date, symbol: info.symbol.clone() });
                }
            }
        }
        // Current year: the latest price.
        let latest = chart.last_price.zip(chart.last_date.clone()).or_else(|| chart.bars.last().map(|b| (b.close, b.date.clone())));
        if let Some((p, date)) = latest {
            let r = if cur == "DKK" { Some(1.0) } else { fx.get(&cur).and_then(|c| c.last_price.or_else(|| fx_on(c, &date))) };
            if let Some(r) = r {
                let native = p / divisor;
                years.insert(current_year, MarketPrice { price: to_ore(native, r), native, currency: cur.clone(), fx: r, date, symbol: info.symbol.clone() });
            }
        }
        if years.is_empty() {
            out.failures.push(Failure { isin: n.isin.clone(), name: n.name.clone(), reason: format!("{}: no prices in the period held", info.symbol) });
        }
        out.prices.insert(n.isin.clone(), years);
    }
    out
}

/// Seconds since the Unix epoch, as i64.
pub fn now() -> i64 {
    crate::ledger::now_unix() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::yahoo::{civil_date, Bar, Split};

    fn q(symbol: &str, exchange: &str) -> Quote {
        serde_json::from_value(serde_json::json!({"symbol": symbol, "exchange": exchange})).unwrap()
    }

    fn qn(symbol: &str, exchange: &str, name: &str) -> Quote {
        serde_json::from_value(serde_json::json!({"symbol": symbol, "exchange": exchange, "longname": name})).unwrap()
    }

    #[test]
    fn finds_xetra_listing_by_exact_name() {
        // ISIN search only returned London (as seen live for IE00B4L5Y983).
        let isin_results = vec![qn("IWDA.L", "LSE", "iShares Core MSCI World UCITS ETF USD (Acc)")];
        let first = pick_symbol("IE00B4L5Y983", &isin_results).unwrap();
        assert_eq!(first.symbol, "IWDA.L");
        let by_name = vec![
            qn("IWDA.L", "LSE", "iShares Core MSCI World UCITS ETF USD (Acc)"),
            qn("EUNL.DE", "GER", "iShares Core  MSCI World UCITS ETF USD (Acc)"),
            qn("XYZ.DE", "GER", "iShares Core MSCI World UCITS ETF USD (Dist)"),
        ];
        assert_eq!(improve_by_name("IE00B4L5Y983", first, &by_name).symbol, "EUNL.DE");
        // A different share class on Xetra is not accepted.
        let only_dist = vec![qn("XYZ.DE", "GER", "iShares Core MSCI World UCITS ETF USD (Dist)")];
        assert_eq!(improve_by_name("IE00B4L5Y983", first, &only_dist).symbol, "IWDA.L");
    }

    #[test]
    fn picks_listing_like_nordnet() {
        let quotes = vec![q("SWDA.L", "LSE"), q("IWDA.AS", "AMS"), q("EUNL.DE", "GER")];
        assert_eq!(pick_symbol("IE00B4L5Y983", &quotes).unwrap().symbol, "EUNL.DE");
        let quotes = vec![q("NOVC.F", "FRA"), q("NOVO-B.CO", "CPH")];
        assert_eq!(pick_symbol("DK0062498333", &quotes).unwrap().symbol, "NOVO-B.CO");
        let quotes = vec![q("NVD.DE", "GER"), q("NVDA", "NMS")];
        assert_eq!(pick_symbol("US67066G1040", &quotes).unwrap().symbol, "NVDA");
    }

    fn chart(bars: &[(&str, f64)], splits: &[(&str, f64)]) -> Chart {
        Chart {
            symbol: "X".into(),
            currency: "DKK".into(),
            exchange: String::new(),
            bars: bars.iter().map(|(d, c)| Bar { date: d.to_string(), close: *c }).collect(),
            splits: splits.iter().map(|(d, r)| Split { date: d.to_string(), ratio: *r }).collect(),
            last_price: None,
            last_date: None,
        }
    }

    #[test]
    fn year_end_close_is_unadjusted_for_later_splits() {
        // Novo-like: 2:1 split in Sept 2023; Yahoo's 2022 close is halved.
        let c = chart(&[("2022-12-30", 460.0), ("2023-01-02", 470.0), ("2023-12-29", 700.0)], &[("2023-09-20", 2.0)]);
        assert_eq!(close_at_year_end(&c, 2022), Some(("2022-12-30".into(), 920.0)));
        assert_eq!(close_at_year_end(&c, 2023), Some(("2023-12-29".into(), 700.0)));
        assert_eq!(close_at_year_end(&c, 2021), None);
    }

    #[test]
    fn minor_units() {
        assert_eq!(major_currency("GBp"), ("GBP".into(), 100.0));
        assert_eq!(major_currency("EUR"), ("EUR".into(), 1.0));
    }

    #[test]
    fn jan1_matches_civil_date() {
        for y in [1970, 2000, 2021, 2024, 2026] {
            assert_eq!(civil_date(jan1(y), 0), format!("{y}-01-01"));
        }
    }
}

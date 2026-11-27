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
use crate::nasdaq;
use crate::openfigi;
use crate::yahoo::{Chart, Client, Quote, Split};

/// How many OpenFIGI candidates are tried on Yahoo before giving up.
const MAX_CANDIDATES: usize = 5;

/// When Yahoo's ISIN search finds nothing: OpenFIGI's tickers for the ISIN, tried
/// on Yahoo in exchange order. The first one with prices wins, and its chart is
/// returned so it isn't fetched twice.
// Spec: PRC-13
async fn via_openfigi(client: &Client, isin: &str, from: i64, to: i64) -> Option<(SymbolInfo, Chart)> {
    let listings = openfigi::Client::new().ok()?.listings(isin).await.ok()?;
    for symbol in openfigi::candidates(&listings, preferred_exchanges(isin)).into_iter().take(MAX_CANDIDATES) {
        if let Ok(chart) = client.chart(&symbol, from, to).await {
            if !chart.bars.is_empty() || chart.last_price.is_some() {
                let info = SymbolInfo { symbol, exchange: chart.exchange.clone(), currency: String::new(), name: String::new(), manual: false };
                return Some((info, chart));
            }
        }
    }
    None
}

/// Preferred Yahoo exchange codes for an ISIN, most preferred first.
// Spec: PRC-2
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
// Spec: PRC-3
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
// Spec: PRC-5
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

/// Yahoo quotes some listings in minor units (GBp = pence).
// Spec: PRC-7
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
// Spec: ACC-5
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

/// A close fetched for one year: the last close of a past year, or the latest
/// price for the current year, in the listing's major currency.
#[derive(Debug, Clone)]
pub struct Close {
    pub year: i32,
    pub date: String,
    pub native: f64,
    pub currency: String,
    pub symbol: String,
}

#[derive(Debug, Default)]
pub struct Fetched {
    pub symbols: BTreeMap<String, SymbolInfo>,
    /// ISIN → (name, closes).
    pub closes: BTreeMap<String, (String, Vec<Close>)>,
    pub failures: Vec<Failure>,
}

impl Fetched {
    /// (currency, year) pairs whose rates converting these closes needs.
    pub fn currency_years(&self) -> BTreeSet<(String, i32)> {
        self.closes
            .values()
            .flat_map(|(_, cs)| cs.iter().map(|c| (c.currency.clone(), c.year)))
            .filter(|(c, _)| c != "DKK" && !c.is_empty())
            .collect()
    }
}

fn jan1(year: i32) -> i64 {
    // Days from 1970-01-01 to Jan 1 of `year` (proleptic Gregorian).
    let y = year as i64 - 1;
    let days = 365 * (y - 1969) + (y / 4 - 1969 / 4) - (y / 100 - 1969 / 100) + (y / 400 - 1969 / 400);
    days * 86_400
}

/// Fetch symbols and closes for `needs` from Yahoo. `known` holds existing
/// symbols: manual ones are always kept. Nothing is converted to DKK here.
// Spec: PRC-4, PRC-5, PRC-8, PRC-11
pub async fn fetch(client: &Client, needs: &[Need], known: &BTreeMap<String, SymbolInfo>, current_year: i32, now: i64) -> Fetched {
    let mut out = Fetched::default();
    // Split events Yahoo knows per ISIN, to un-adjust Nasdaq's closes as well.
    let mut splits: BTreeMap<String, Vec<Split>> = BTreeMap::new();
    for n in needs {
        let fail = |reason: String| Failure { isin: n.isin.clone(), name: n.name.clone(), reason };
        let (from, to) = (jan1(n.first_year) - 15 * 86_400, now + 86_400);
        let mut prefetched: Option<Chart> = None;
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
                        let found = SymbolInfo {
                            symbol: q.symbol.clone(),
                            exchange: if q.exch_disp.is_empty() { q.exchange.clone() } else { q.exch_disp.clone() },
                            currency: String::new(),
                            name: q.name(),
                            manual: false,
                        };
                        // Still not on the first-choice exchange: OpenFIGI may know a
                        // better-ranked listing that Yahoo's search left out.
                        let found_rank = rank(&n.isin, &q.exchange).unwrap_or(usize::MAX);
                        match (found_rank > 0).then_some(()) {
                            Some(()) => match via_openfigi(client, &n.isin, from, to).await {
                                Some((better, chart)) if rank(&n.isin, &chart.exchange).unwrap_or(usize::MAX) < found_rank => {
                                    prefetched = Some(chart);
                                    SymbolInfo { name: found.name, ..better }
                                }
                                _ => found,
                            },
                            None => found,
                        }
                    }
                    None => match via_openfigi(client, &n.isin, from, to).await {
                        Some((info, chart)) => {
                            prefetched = Some(chart);
                            info
                        }
                        None => {
                            out.failures.push(fail(
                                "Not found on Yahoo Finance, by ISIN or through OpenFIGI. Set the symbol by hand.".into(),
                            ));
                            continue;
                        }
                    },
                },
                Err(e) => {
                    out.failures.push(fail(e));
                    continue;
                }
            },
        };
        let fetched_chart = match prefetched {
            Some(c) => Ok(c),
            None => client.chart(&info.symbol, from, to).await,
        };
        let chart = match fetched_chart {
            Ok(c) => c,
            Err(e) => {
                out.symbols.insert(n.isin.clone(), info.clone());
                out.failures.push(fail(format!("{}: {e}", info.symbol)));
                continue;
            }
        };
        splits.insert(n.isin.clone(), chart.splits.clone());
        let (cur, divisor) = major_currency(&chart.currency);
        let mut info = info;
        info.currency = cur.clone();
        let close = |year: i32, date: String, price: f64| Close {
            year,
            date,
            native: price / divisor,
            currency: cur.clone(),
            symbol: info.symbol.clone(),
        };
        let mut closes: Vec<Close> = (n.first_year..current_year)
            .filter_map(|y| close_at_year_end(&chart, y).map(|(date, c)| close(y, date, c)))
            .collect();
        // Current year: the latest price.
        let latest = chart.last_price.zip(chart.last_date.clone()).or_else(|| chart.bars.last().map(|b| (b.close, b.date.clone())));
        if let Some((p, date)) = latest {
            closes.push(close(current_year, date, p));
        }
        out.symbols.insert(n.isin.clone(), info);
        out.closes.insert(n.isin.clone(), (n.name.clone(), closes));
    }
    fill_from_nasdaq(&mut out, needs, &splits, current_year, now).await;
    for n in needs {
        if out.closes.get(&n.isin).is_none_or(|(_, cs)| cs.is_empty())
            && !out.failures.iter().any(|f| f.isin == n.isin)
        {
            out.failures.push(Failure { isin: n.isin.clone(), name: n.name.clone(), reason: "No prices in the period held.".into() });
        }
    }
    out
}

/// Year ends Yahoo has no close for, taken from Nasdaq Nordic's official prices
/// when it lists the ISIN. An ISIN that gets prices this way loses its Yahoo
/// failure: it is no longer missing anything Nasdaq could give.
// Spec: PRC-14
async fn fill_from_nasdaq(
    out: &mut Fetched,
    needs: &[Need],
    splits: &BTreeMap<String, Vec<Split>>,
    current_year: i32,
    now: i64,
) {
    let Ok(nasdaq) = nasdaq::Client::new() else { return };
    let today = crate::yahoo::civil_date(now, 0);
    for n in needs {
        let have: BTreeSet<i32> =
            out.closes.get(&n.isin).map(|(_, cs)| cs.iter().map(|c| c.year).collect()).unwrap_or_default();
        let missing: Vec<i32> = (n.first_year..=current_year).filter(|y| !have.contains(y)).collect();
        let (Some(first), Some(last)) = (missing.first(), missing.last()) else { continue };
        let Ok(Some(inst)) = nasdaq.find(&n.isin).await else { continue };
        let to = std::cmp::min(format!("{last}-12-31"), today.clone());
        let Ok(bars) = nasdaq.closes(&inst, &format!("{}-12-01", first), &to).await else { continue };
        let chart = Chart {
            symbol: format!("Nasdaq {}", inst.symbol),
            currency: inst.currency.clone(),
            exchange: "Nasdaq Nordic".into(),
            bars,
            splits: splits.get(&n.isin).cloned().unwrap_or_default(),
            last_price: None,
            last_date: None,
        };
        let (cur, divisor) = major_currency(&chart.currency);
        let added: Vec<Close> = missing
            .iter()
            .filter_map(|&y| {
                // The current year takes the latest close; past years their last one.
                let (date, close) = if y == current_year {
                    let b = chart.bars.iter().rev().find(|b| b.date.starts_with(&format!("{y}-")))?;
                    (b.date.clone(), b.close)
                } else {
                    close_at_year_end(&chart, y)?
                };
                Some(Close { year: y, date, native: close / divisor, currency: cur.clone(), symbol: chart.symbol.clone() })
            })
            .collect();
        if added.is_empty() {
            continue;
        }
        let entry = out.closes.entry(n.isin.clone()).or_insert_with(|| (n.name.clone(), Vec::new()));
        entry.1.extend(added);
        entry.1.sort_by_key(|c| c.year);
        out.failures.retain(|f| f.isin != n.isin);
    }
}

/// Convert fetched closes to DKK prices. `rate` gives micro-DKK per unit of a
/// currency on a day (the reference rate, or the closest earlier day's).
// Spec: PRC-7, PRC-10
pub fn price(
    fetched: &Fetched,
    rate: impl Fn(&str, &str) -> Option<i64>,
) -> (BTreeMap<String, BTreeMap<i32, MarketPrice>>, Vec<Failure>) {
    let mut prices = BTreeMap::new();
    let mut failures = Vec::new();
    for (isin, (name, closes)) in &fetched.closes {
        let mut years = BTreeMap::new();
        let mut missing_rate = Vec::new();
        for c in closes {
            let r = if c.currency == "DKK" { Some(1_000_000) } else { rate(&c.currency, &c.date) };
            match r {
                Some(r) => {
                    let fx = r as f64 / 1_000_000.0;
                    years.insert(c.year, MarketPrice {
                        price: to_ore(c.native, fx),
                        native: c.native,
                        currency: c.currency.clone(),
                        fx,
                        date: c.date.clone(),
                        symbol: c.symbol.clone(),
                    });
                }
                None => missing_rate.push(format!("{} {}", c.currency, c.date)),
            }
        }
        if !missing_rate.is_empty() {
            failures.push(Failure {
                isin: isin.clone(),
                name: name.clone(),
                reason: format!("no exchange rate for {}", missing_rate.join(", ")),
            });
        }
        prices.insert(isin.clone(), years);
    }
    (prices, failures)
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

    // Spec: PRC-3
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

    // Spec: PRC-2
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

    // Spec: PRC-5
    #[test]
    fn year_end_close_is_unadjusted_for_later_splits() {
        // Novo-like: 2:1 split in Sept 2023; Yahoo's 2022 close is halved.
        let c = chart(&[("2022-12-30", 460.0), ("2023-01-02", 470.0), ("2023-12-29", 700.0)], &[("2023-09-20", 2.0)]);
        assert_eq!(close_at_year_end(&c, 2022), Some(("2022-12-30".into(), 920.0)));
        assert_eq!(close_at_year_end(&c, 2023), Some(("2023-12-29".into(), 700.0)));
        assert_eq!(close_at_year_end(&c, 2021), None);
    }

    // Spec: PRC-7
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

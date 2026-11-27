//! Runs the (Lean-verified) model over one account and aggregates the answer to the
//! key question:
//!
//! > Of this year's return, how much is lager, how much is realisation (realised now
//! > vs. deferred), and how much is dividends?
//!
//! In a frit depot, each instrument is lager or realisation by its classification.
//! In an aktiesparekonto or pension account, everything is lager.
//!
//! For each instrument and year the model satisfies (see `lean/Wallstreet/Theorems.lean`)
//!
//! ```text
//! growth = lager                                   (lager instruments)
//! growth = realised + Δ unrealised                 (realisation instruments)
//! return = growth + dividends
//! ```

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use crate::accounts::Account;
use crate::events::{self, CostNeed};
use crate::fx::Fx;
use crate::ledger::{current_year, Classification, Ledger, MarketPrice, SymbolInfo};
use crate::model::{self, PEvent, Regime, Trade, QTY_SCALE};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ClassificationSource {
    /// Fixed by the account type (aktiesparekonto, pension).
    Account,
    Override,
    Positivliste,
    Default,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstrumentYear {
    pub year: i32,
    pub qty: i64,
    pub cost: i64,
    pub purchases: i64,
    pub proceeds: i64,
    pub realised: i64,
    pub dividends: i64,
    pub withholding: i64,
    pub value_start: Option<i64>,
    pub value_end: Option<i64>,
    pub lager: Option<i64>,
    pub unrealised_end: Option<i64>,
    pub unrealised_change: Option<i64>,
    pub growth: Option<i64>,
    /// Year-end price used (øre per unit): manual if entered, else market.
    pub price: Option<i64>,
    pub price_source: Option<PriceSource>,
    /// Where a manual price came from, when known (a statement).
    pub price_note: Option<String>,
    /// The market price for the year, if fetched (also when overridden).
    pub market: Option<MarketPrice>,
    /// True when the position is open at year end, so a price is needed.
    pub price_needed: bool,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PriceSource {
    Manual,
    Market,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstrumentReport {
    pub isin: String,
    pub name: String,
    pub symbol: Option<SymbolInfo>,
    pub classification: Classification,
    pub classification_source: ClassificationSource,
    pub on_positivliste: bool,
    /// Cash per unit of the latest buy/sell, fees included (øre). A hint for entering prices.
    pub last_trade_price: Option<i64>,
    pub trade_count: usize,
    pub warnings: Vec<String>,
    pub cost_needed: Vec<CostNeed>,
    pub years: Vec<InstrumentYear>,
}

/// A sum over holdings: the sum of every known figure, and the holdings whose
/// figure is unknown (a missing price) and is therefore left out. Money is
/// independent: what is known counts even when another holding's amount isn't.
#[derive(Debug, Default, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Figure {
    pub value: i64,
    /// ISINs whose figure is left out of `value`. Empty means complete.
    pub missing: Vec<String>,
}

impl Figure {
    // Spec: MOD-6, RET-6
    fn add(&mut self, v: Option<i64>, isin: &str) {
        match v {
            Some(x) => self.value += x,
            None if !self.missing.iter().any(|m| m == isin) => self.missing.push(isin.to_string()),
            None => {}
        }
    }

    pub fn is_complete(&self) -> bool {
        self.missing.is_empty()
    }
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YearSummary {
    pub year: i32,
    pub is_current: bool,
    /// Total change in value (price growth), excluding dividends.
    pub growth: Figure,
    /// Realisation gains realised by sales this year.
    pub realised: i64,
    /// All lager gains (aktie + kapital in a frit depot; everything in ASK/pension).
    pub lager: Figure,
    /// Lager gains on positivliste instruments (aktieindkomst).
    pub lager_aktie: Figure,
    /// Lager gains on other investment companies (kapitalindkomst).
    pub lager_kapital: Figure,
    /// Change in unrealised realisation gains (deferred until sold).
    pub unrealised_change: Figure,
    /// Unrealised realisation gains at year end.
    pub unrealised_end: Figure,
    /// Gross dividends received.
    pub dividends: i64,
    /// Dividend tax withheld at source (positive = withheld).
    pub withholding: i64,
    pub value_end: Figure,
    /// ISINs that need a year-end price for this year.
    pub missing_prices: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FxNeed {
    pub currency: String,
    pub year: i32,
    pub rows: usize,
    pub unconverted: usize,
    /// Mean ECB reference rate that year (micro-DKK per unit).
    pub reference_rate: Option<i64>,
    /// Mean rate implied by the ledger's own currency exchanges that year
    /// (micro-DKK per unit).
    pub ledger_rate: Option<i64>,
    pub manual_rate: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub account: Account,
    pub current_year: i32,
    pub years: Vec<YearSummary>,
    pub instruments: Vec<InstrumentReport>,
    pub fx_needs: Vec<FxNeed>,
    pub warnings: Vec<String>,
}

fn to_i64(v: i128) -> i64 {
    v.clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

// Spec: MOD-2, MOD-3
pub fn classify(ledger: &Ledger, isin: &str) -> (Classification, ClassificationSource, bool) {
    let on_list = ledger.positivliste.as_ref().is_some_and(|p| p.entries.contains_key(isin));
    if let Some(c) = ledger.overrides.get(isin) {
        (*c, ClassificationSource::Override, on_list)
    } else if on_list {
        (Classification::LagerAktie, ClassificationSource::Positivliste, true)
    } else {
        (Classification::Realisation, ClassificationSource::Default, false)
    }
}

fn event_year(e: &PEvent) -> i32 {
    match e {
        PEvent::Trade { year, .. } | PEvent::Exchange { year, .. } => *year,
    }
}

// Spec: ACC-4, MOD-7, RET-4, RET-5, FX-4
pub fn build_report(ledger: &Ledger, account: &Account) -> Report {
    let this_year = current_year();
    let fx = Fx::from_ledger(ledger);
    let built = events::build(ledger, &fx, &account.depots);
    let all_lager = account.kind.all_lager();
    let warnings = built.warnings.clone();

    // Instruments: every ISIN touched by an event, in ISIN order.
    let mut isins: Vec<String> = built
        .events
        .iter()
        .flat_map(|e| match e {
            PEvent::Trade { isin, .. } => vec![isin.clone()],
            PEvent::Exchange { outs, ins, .. } => outs.iter().chain(ins).map(|(i, _)| i.clone()).collect(),
        })
        .collect();
    isins.sort();
    isins.dedup();

    let first_year = built
        .events
        .iter()
        .map(event_year)
        .chain(built.unattributed_dividends.keys().copied())
        .min()
        .unwrap_or(this_year);
    let last_year = built.events.iter().map(event_year).max().unwrap_or(this_year).max(this_year);
    let years: Vec<i32> = (first_year..=last_year).collect();

    let classes: HashMap<&str, (Classification, ClassificationSource, bool)> = isins
        .iter()
        .map(|i| {
            let c = classify(ledger, i);
            (i.as_str(), if all_lager { (Classification::Lager, ClassificationSource::Account, c.2) } else { c })
        })
        .collect();
    let instruments: Vec<(String, Regime)> = isins
        .iter()
        .map(|i| {
            let regime = match classes[i.as_str()].0 {
                Classification::Realisation => Regime::Realisation,
                Classification::Lager | Classification::LagerAktie | Classification::LagerKapital => Regime::Lager,
            };
            (i.clone(), regime)
        })
        .collect();
    // Effective prices: a manual price wins over a market price.
    // Spec: PRC-9
    let effective = |isin: &str, y: i32| -> Option<(i64, PriceSource)> {
        ledger
            .prices
            .get(isin)
            .and_then(|m| m.get(&y))
            .map(|p| (*p, PriceSource::Manual))
            .or_else(|| ledger.market_prices.get(isin).and_then(|m| m.get(&y)).map(|p| (p.price, PriceSource::Market)))
    };
    let prices: HashMap<String, Vec<(i32, i128)>> = isins
        .iter()
        .map(|i| (i.clone(), years.iter().filter_map(|y| effective(i, *y).map(|(p, _)| (*y, p as i128))).collect()))
        .collect();

    let results = model::analyse_portfolio(&built.events, &instruments, &prices, &years);

    let mut summaries: BTreeMap<i32, YearSummary> = years
        .iter()
        .map(|&y| {
            (y, YearSummary {
                year: y,
                is_current: y == this_year,
                dividends: built.unattributed_dividends.get(&y).copied().unwrap_or(0),
                withholding: built.unattributed_withholding.get(&y).copied().unwrap_or(0),
                ..Default::default()
            })
        })
        .collect();

    let mut reports = Vec::new();
    for ((isin, regime), (_, rs)) in instruments.iter().zip(&results) {
        let (classification, source, on_list) = classes[isin.as_str()];
        let mut inst_warnings = built.warnings_by_isin.get(isin).cloned().unwrap_or_default();
        if *regime == Regime::Lager && built.left_at_cost.contains(isin) {
            inst_warnings.push(
                "Units of this lager instrument left at average cost rather than market value, so that year's lager gain is approximate.".into(),
            );
        }

        let mut prev_cost: i128 = 0;
        let mut inst_years = Vec::new();
        for r in rs {
            let withholding = built.withholding.get(&(isin.clone(), r.year)).copied().unwrap_or(0);
            let price_needed = r.pool.qty != 0;
            let unrealised_start = match regime {
                Regime::Realisation => r.value_start.map(|s| s - prev_cost),
                Regime::Lager => Some(0),
            };
            let unrealised_change = r.unrealised_end.zip(unrealised_start).map(|(e, s)| e - s);
            let growth = r.value_end.zip(r.value_start).map(|(e, s)| e + r.proceeds - s - r.purchases);
            debug_assert!(match (growth, unrealised_change, r.lager) {
                (Some(g), Some(du), Some(l)) => g == r.realised + du + l,
                _ => true,
            });
            let active = r.pool.qty != 0 || r.purchases != 0 || r.proceeds != 0 || r.dividends != 0 || withholding != 0;

            let s = summaries.get_mut(&r.year).unwrap();
            s.realised += to_i64(r.realised);
            s.dividends += to_i64(r.dividends);
            s.withholding += withholding;
            s.growth.add(growth.map(to_i64), isin);
            let lager = r.lager.map(to_i64);
            s.lager.add(lager, isin);
            match classification {
                Classification::LagerAktie => s.lager_aktie.add(lager, isin),
                Classification::LagerKapital => s.lager_kapital.add(lager, isin),
                Classification::Realisation | Classification::Lager => {}
            }
            s.unrealised_change.add(unrealised_change.map(to_i64), isin);
            s.unrealised_end.add(r.unrealised_end.map(to_i64), isin);
            s.value_end.add(r.value_end.map(to_i64), isin);
            if price_needed && r.value_end.is_none() {
                s.missing_prices.push(isin.clone());
            }

            if active {
                inst_years.push(InstrumentYear {
                    year: r.year,
                    qty: to_i64(r.pool.qty),
                    cost: to_i64(r.pool.cost),
                    purchases: to_i64(r.purchases),
                    proceeds: to_i64(r.proceeds),
                    realised: to_i64(r.realised),
                    dividends: to_i64(r.dividends),
                    withholding,
                    value_start: r.value_start.map(to_i64),
                    value_end: r.value_end.map(to_i64),
                    lager,
                    unrealised_end: r.unrealised_end.map(to_i64),
                    unrealised_change: unrealised_change.map(to_i64),
                    growth: growth.map(to_i64),
                    price: effective(isin, r.year).map(|(p, _)| p),
                    price_source: effective(isin, r.year).map(|(_, s)| s),
                    price_note: ledger
                        .price_notes
                        .get(isin)
                        .and_then(|m| m.get(&r.year))
                        .filter(|_| ledger.prices.get(isin).is_some_and(|m| m.contains_key(&r.year)))
                        .cloned(),
                    market: ledger.market_prices.get(isin).and_then(|m| m.get(&r.year)).cloned(),
                    price_needed,
                });
            }
            prev_cost = r.pool.cost;
        }
        if rs.iter().any(|r| r.pool.qty < 0) {
            inst_warnings
                .push("More units sold than held. Is the full history imported, or is a corporate action missing?".into());
        }

        // Trades on this ISIN, for the count and the last-price hint.
        let trades: Vec<(i128, i128)> = built
            .events
            .iter()
            .filter_map(|e| match e {
                PEvent::Trade { isin: i, trade: Trade::Buy { qty, amount } | Trade::Sell { qty, amount }, .. }
                    if i == isin =>
                {
                    Some((*qty, *amount))
                }
                _ => None,
            })
            .collect();

        reports.push(InstrumentReport {
            isin: isin.clone(),
            name: built.names.get(isin).cloned().unwrap_or_default(),
            symbol: ledger.symbols.get(isin).cloned(),
            classification,
            classification_source: source,
            on_positivliste: on_list,
            last_trade_price: trades.last().filter(|(q, _)| *q > 0).map(|(q, a)| to_i64(a * QTY_SCALE / q)),
            trade_count: trades.len(),
            warnings: inst_warnings,
            cost_needed: built.cost_needed.iter().filter(|c| &c.isin == isin).cloned().collect(),
            years: inst_years,
        });
    }

    let fx_needs = built
        .fx_needs
        .iter()
        .map(|((cur, year), n)| FxNeed {
            currency: cur.clone(),
            year: *year,
            rows: n.rows,
            unconverted: n.unconverted,
            reference_rate: fx.reference_mean(cur, *year),
            ledger_rate: fx.implied_mean(cur, *year),
            manual_rate: ledger.fx_rates.get(cur).and_then(|m| m.get(year)).copied(),
        })
        .collect();

    Report {
        account: account.clone(),
        current_year: this_year,
        years: summaries.into_values().rev().collect(),
        instruments: reports,
        fx_needs,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{find, FRIT_ID};
    use crate::ledger::DepotKind;
    use crate::nordnet::{Transaction, TxKind};

    fn frit(l: &Ledger) -> Report {
        build_report(l, &find(l, FRIT_ID).unwrap())
    }

    fn tx(id: &str, depot: &str, date: &str, kind: TxKind, isin: &str, qty: i64, amount: i64) -> Transaction {
        Transaction {
            key: format!("{depot}:{id}"),
            nordnet_id: id.into(),
            depot: depot.into(),
            trade_date: date.into(),
            booking_date: date.into(),
            kind,
            raw_type: String::new(),
            name: isin.into(),
            isin: isin.into(),
            instrument_type: String::new(),
            qty: qty.abs() * 1_000_000,
            qty_signed: qty * 1_000_000,
            total_qty: None,
            purchase_value: None,
            verification: String::new(),
            amount,
            currency: "DKK".into(),
            fees: 0,
            cancelled: false,
            text: String::new(),
        }
    }

    // Spec: RET-2, RET-3, RET-4
    #[test]
    fn splits_growth_between_regimes() {
        let mut l = Ledger::default();
        l.merge(vec![
            tx("1", "D", "2023-02-01", TxKind::Buy, "STOCK", 10, -100_000),
            tx("2", "D", "2023-02-01", TxKind::Buy, "ETF", 10, -100_000),
            tx("3", "D", "2024-05-01", TxKind::Sell, "STOCK", 5, 70_000),
            tx("4", "D", "2024-06-01", TxKind::Dividend, "STOCK", 5, 1_500),
        ]);
        l.overrides.insert("ETF".into(), Classification::LagerAktie);
        l.prices.insert("STOCK".into(), BTreeMap::from([(2023, 12_000), (2024, 13_000)]));
        l.prices.insert("ETF".into(), BTreeMap::from([(2023, 11_000), (2024, 12_500)]));

        let r = frit(&l);
        let y2023 = r.years.iter().find(|y| y.year == 2023).unwrap();
        assert_eq!(y2023.lager_aktie.value, 10_000);
        assert_eq!(y2023.realised, 0);
        assert_eq!(y2023.unrealised_change.value, 20_000);
        assert_eq!(y2023.growth.value, 30_000);

        let y2024 = r.years.iter().find(|y| y.year == 2024).unwrap();
        assert_eq!(y2024.lager_aktie.value, 15_000);
        assert_eq!(y2024.realised, 20_000);
        assert_eq!(y2024.unrealised_change.value, -5_000);
        assert_eq!(y2024.growth.value, 30_000);
        assert_eq!(y2024.dividends, 1_500);
    }

    // Spec: MOD-6, RET-6
    #[test]
    fn a_missing_price_leaves_out_only_that_holding() {
        let mut l = Ledger::default();
        l.merge(vec![
            tx("1", "D", "2023-02-01", TxKind::Buy, "PRICED", 10, -100_000),
            tx("2", "D", "2023-02-01", TxKind::Buy, "UNPRICED", 10, -100_000),
        ]);
        l.overrides.insert("PRICED".into(), Classification::LagerAktie);
        l.overrides.insert("UNPRICED".into(), Classification::LagerAktie);
        l.prices.insert("PRICED".into(), BTreeMap::from([(2023, 11_000)]));
        let r = frit(&l);
        let y = r.years.iter().find(|y| y.year == 2023).unwrap();
        // The priced holding's lager gain counts; the other is named, not guessed.
        assert_eq!(y.lager_aktie, Figure { value: 10_000, missing: vec!["UNPRICED".into()] });
        assert_eq!(y.value_end, Figure { value: 110_000, missing: vec!["UNPRICED".into()] });
        assert!(!y.growth.is_complete());
        assert_eq!(y.missing_prices, vec!["UNPRICED".to_string()]);
    }

    // Spec: ACC-2, ACC-3, ACC-4
    #[test]
    fn pools_frit_depots_and_ignores_ask() {
        let mut l = Ledger::default();
        l.merge(vec![
            tx("1", "A", "2023-01-01", TxKind::Buy, "X", 10, -100_000),
            tx("2", "B", "2023-01-02", TxKind::Buy, "X", 10, -200_000),
            tx("3", "A", "2023-06-01", TxKind::Sell, "X", 10, 180_000),
            tx("4", "ASK", "2023-01-01", TxKind::Buy, "X", 100, -1_000_000),
        ]);
        l.depot_kinds.insert("ASK".into(), DepotKind::Aktiesparekonto);
        let r = frit(&l);
        let y = r.years.iter().find(|y| y.year == 2023).unwrap();
        // Pooled average cost is 15 000 per unit, so selling 10 for 180 000 realises 30 000.
        assert_eq!(y.realised, 30_000);
        assert_eq!(r.account.depots, vec!["A".to_string(), "B".to_string()]);

        // The ASK is its own account, where everything is lager.
        l.prices.insert("X".into(), BTreeMap::from([(2023, 11_000)]));
        let ask = build_report(&l, &find(&l, "ASK").unwrap());
        let y = ask.years.iter().find(|y| y.year == 2023).unwrap();
        assert_eq!(y.realised, 0);
        assert_eq!(y.lager.value, 1_100_000 - 1_000_000);
        assert_eq!(ask.instruments[0].classification, Classification::Lager);
    }

    // Spec: CA-2, CA-3, CA-5
    #[test]
    fn split_and_exchange_from_ledger_rows() {
        let mut l = Ledger::default();
        let mut split = tx("2", "D", "2024-01-10", TxKind::CorporateAction, "X", 30, 0);
        split.raw_type = "Split overf. VP".into();
        split.total_qty = Some(40_000_000); // 10 → 40 units
        let mut out = tx("3", "D", "2024-06-01", TxKind::CorporateAction, "X", -40, 0);
        out.raw_type = "BYTTE UDTAG VP".into();
        let mut inn = tx("4", "D", "2024-06-01", TxKind::CorporateAction, "Y", 20, 0);
        inn.raw_type = "BYTTE INDLÆG VP".into();
        l.merge(vec![tx("1", "D", "2023-01-01", TxKind::Buy, "X", 10, -100_000), split, out, inn]);
        let r = frit(&l);
        let y = r.instruments.iter().find(|i| i.isin == "Y").unwrap();
        let last = y.years.last().unwrap();
        assert_eq!((last.qty, last.cost), (20_000_000, 100_000));
        let y24 = r.years.iter().find(|s| s.year == 2024).unwrap();
        assert_eq!(y24.realised, 0);
    }

    // Spec: FX-6
    #[test]
    fn foreign_settlement_uses_the_reference_rate_of_the_trade_date() {
        let mut l = Ledger::default();
        // A Saturday buy, settled from a EUR account: Friday's rate applies.
        let mut buy = tx("1", "D", "2024-12-28", TxKind::Buy, "IE1", 1, -10_000);
        buy.currency = "EUR".into();
        l.merge(vec![buy]);
        l.fx_reference.insert(
            "EUR".into(),
            BTreeMap::from([("2024-12-27".to_string(), 7_460_200), ("2024-12-30".to_string(), 7_460_000)]),
        );
        let r = frit(&l);
        assert_eq!(r.instruments[0].years[0].cost, 74_602);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    }

    // Spec: FX-2, FX-3
    #[test]
    fn foreign_settlement_uses_ledger_fx_rows() {
        let mut l = Ledger::default();
        let mut dkk = tx("1", "D", "2024-01-05", TxKind::Other, "", 0, -68_950);
        dkk.raw_type = "VALUTAVEKSLING".into();
        let mut usd = tx("2", "D", "2024-01-05", TxKind::Other, "", 0, 10_000);
        usd.raw_type = "VALUTAVEKSLING".into();
        usd.currency = "USD".into();
        let mut buy = tx("3", "D", "2024-02-01", TxKind::Buy, "US1", 1, -10_000);
        buy.currency = "USD".into();
        l.merge(vec![dkk, usd, buy]);
        let r = frit(&l);
        let i = &r.instruments[0];
        assert_eq!(i.years[0].cost, 68_950);
        assert_eq!(r.fx_needs[0].ledger_rate, Some(6_895_000));
    }
}

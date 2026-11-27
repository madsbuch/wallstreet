//! Ledger → model events for one account: one depot, or all frit depots pooled.
//!
//! The ledger is the only source of data. Each row becomes:
//!
//! * **Buy/Sell** → `Trade::Buy`/`Trade::Sell` with the DKK cash amount (fees
//!   included).
//! * **Dividend** (incl. corrections) → `Trade::Dividend` with the signed DKK amount.
//! * **Tax** linked to an ISIN → withholding tax on dividends. This is reported, not
//!   modelled.
//! * **Holding movements** (splits, exchanges, emissions, transfers, rights) are
//!   grouped per trade date. Each row's unit change comes from `Totalt antal` (the
//!   depot's holding after the row) when present, otherwise from the label's
//!   direction or the sign of `Antal`. Changes are then netted per ISIN across the
//!   account's depots, so transfers between your own frit depots cancel out. The net
//!   changes become:
//!   - units out *and* in on the same day → `PEvent::Exchange`: the cost basis
//!     moves from the old to the new instruments (Lean `resolve`);
//!   - only in: a `Buy` if cash was paid or a cost is known (`Indkøbsværdi`, or one
//!     entered by hand), otherwise an `Adjust` (splits, rights, or a transfer with
//!     unknown cost, which is flagged);
//!   - only out: a `Sell` if cash was received (e.g. a redemption), an `Adjust` for
//!     reverse splits, otherwise units leaving the account at their average cost
//!     (no gain realised; flagged).

// Spec: LED-1
use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::Serialize;

use crate::fx::Fx;
use crate::ledger::Ledger;
use crate::model::{PEvent, Trade};
use crate::nordnet::{direction_hint, is_holding_movement, Transaction, TxKind};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CostNeed {
    pub key: String,
    pub date: String,
    pub isin: String,
    pub qty: i64,
    pub raw_type: String,
    pub cost: Option<i64>,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct FxNeedAcc {
    pub rows: usize,
    pub unconverted: usize,
}

#[derive(Debug, Default)]
pub struct Built {
    pub events: Vec<PEvent>,
    pub names: BTreeMap<String, String>,
    /// (ISIN, year) → withholding tax in øre (positive = withheld).
    pub withholding: BTreeMap<(String, i32), i64>,
    /// Dividends and withholding tax without an ISIN, per year.
    pub unattributed_dividends: BTreeMap<i32, i64>,
    pub unattributed_withholding: BTreeMap<i32, i64>,
    pub warnings_by_isin: BTreeMap<String, Vec<String>>,
    pub warnings: Vec<String>,
    /// (currency, year) → rows settled in that currency.
    pub fx_needs: BTreeMap<(String, i32), FxNeedAcc>,
    /// Transfers in with no known cost. They are only flagged when no cost has
    /// been entered by hand, but each one is listed with its current cost.
    pub cost_needed: Vec<CostNeed>,
    /// ISINs with units leaving the pool at cost (relevant for lager instruments).
    pub left_at_cost: BTreeSet<String>,
}

impl Built {
    fn warn(&mut self, isin: &str, msg: String) {
        let w = self.warnings_by_isin.entry(isin.to_string()).or_default();
        if !w.contains(&msg) {
            w.push(msg);
        }
    }
}

fn sort_key(t: &Transaction) -> (String, String, u128, String) {
    (
        t.trade_date.clone(),
        t.booking_date.clone(),
        t.nordnet_id.parse().unwrap_or(u128::MAX),
        t.key.clone(),
    )
}

/// The rows the analysis uses for these depots, chronologically.
// Spec: NOR-5
pub fn scope_transactions<'a>(ledger: &'a Ledger, depots: &[String]) -> Vec<&'a Transaction> {
    let mut txs: Vec<&Transaction> =
        ledger.transactions.values().filter(|t| !t.cancelled && depots.contains(&t.depot)).collect();
    txs.sort_by_key(|t| sort_key(t));
    txs
}

struct Movement<'a> {
    tx: &'a Transaction,
    delta: i64,
    cash: i64,
}

// Spec: CA-1, CA-2, CA-10, RET-5
pub fn build(ledger: &Ledger, fx: &Fx, depots: &[String]) -> Built {
    let txs = scope_transactions(ledger, depots);
    let mut b = Built::default();
    let mut holding: HashMap<(String, String), i64> = HashMap::new();
    let mut pending: Vec<Movement> = Vec::new();
    let mut pending_date = String::new();

    for t in txs {
        if t.trade_date != pending_date && !pending.is_empty() {
            flush(&mut b, ledger, std::mem::take(&mut pending));
        }
        pending_date = t.trade_date.clone();
        let Some(year) = t.year() else { continue };
        if !t.isin.is_empty() && !t.name.is_empty() {
            b.names.insert(t.isin.clone(), t.name.clone());
        }

        // Cash amounts the model uses go through FX conversion. Currency-exchange
        // rows and plain cash movements are not used, so they are skipped.
        let used = !t.isin.is_empty() || matches!(t.kind, TxKind::Dividend | TxKind::Tax);
        let cash = if t.amount == 0 || !used || crate::fx::is_fx_transaction(t) {
            0
        } else {
            let need_key = (t.currency.to_uppercase(), year);
            match fx.to_dkk(t.amount, &t.currency, &t.trade_date) {
                Some((v, src)) => {
                    if src != crate::fx::Source::Dkk {
                        b.fx_needs.entry(need_key).or_default().rows += 1;
                    }
                    v
                }
                None => {
                    let n = b.fx_needs.entry(need_key).or_default();
                    n.rows += 1;
                    n.unconverted += 1;
                    t.amount
                }
            }
        };

        let hkey = (t.depot.clone(), t.isin.clone());
        match t.kind {
            TxKind::Buy | TxKind::Sell if !t.isin.is_empty() => {
                let h = holding.entry(hkey).or_default();
                let trade = if t.kind == TxKind::Buy {
                    *h += t.qty;
                    Trade::Buy { qty: t.qty as i128, amount: cash.unsigned_abs() as i128 }
                } else {
                    *h -= t.qty;
                    Trade::Sell { qty: t.qty as i128, amount: cash.unsigned_abs() as i128 }
                };
                if let Some(tq) = t.total_qty {
                    if tq != *h {
                        let msg = format!(
                            "Holding in depot {} doesn't match Nordnet's 'Totalt antal' from {}. Is the full history imported?",
                            t.depot, t.trade_date
                        );
                        *h = tq;
                        b.warn(&t.isin, msg);
                    }
                }
                b.events.push(PEvent::Trade { isin: t.isin.clone(), year, trade });
            }
            TxKind::Dividend => {
                if t.isin.is_empty() {
                    *b.unattributed_dividends.entry(year).or_default() += cash;
                } else {
                    b.events.push(PEvent::Trade {
                        isin: t.isin.clone(),
                        year,
                        trade: Trade::Dividend { amount: cash as i128 },
                    });
                }
            }
            TxKind::Tax => {
                let ty = t.raw_type.to_uppercase();
                if !t.isin.is_empty() {
                    *b.withholding.entry((t.isin.clone(), year)).or_default() -= cash;
                } else if ty.contains("UDB") || ty.contains("KUP") || ty.contains("DIVIDEND") {
                    *b.unattributed_withholding.entry(year).or_default() -= cash;
                }
            }
            _ if is_holding_movement(t) => {
                let h = holding.entry(hkey).or_default();
                let delta = match t.total_qty {
                    Some(tq) => tq - *h,
                    None => {
                        let sign = direction_hint(&t.raw_type).unwrap_or(if t.qty_signed < 0 { -1 } else { 1 });
                        sign * t.qty
                    }
                };
                *h += delta;
                pending.push(Movement { tx: t, delta, cash });
            }
            _ => {}
        }
    }
    if !pending.is_empty() {
        flush(&mut b, ledger, pending);
    }

    for ((cur, year), n) in &b.fx_needs {
        if n.unconverted > 0 {
            b.warnings.push(format!(
                "{} row(s) in {cur} from {year} couldn't be converted to DKK: no exchange rate is known for their dates. Fetch exchange rates under Data, or enter a rate there.",
                n.unconverted
            ));
        }
    }
    b
}

fn has_word(rows: &[&Movement], w: &str) -> bool {
    rows.iter().any(|m| m.tx.raw_type.to_uppercase().contains(w))
}

// Spec: CA-1, CA-3, CA-5, CA-6, CA-7, CA-8, CA-9, CA-11
fn flush(b: &mut Built, ledger: &Ledger, group: Vec<Movement>) {
    let Some(year) = group[0].tx.year() else { return };
    let date = group[0].tx.trade_date.clone();

    // Net per ISIN across the pooled depots.
    let mut by_isin: BTreeMap<String, Vec<&Movement>> = BTreeMap::new();
    for m in &group {
        by_isin.entry(m.tx.isin.clone()).or_default().push(m);
    }
    let mut outs = Vec::new();
    let mut ins = Vec::new();
    for (isin, rows) in &by_isin {
        let net: i64 = rows.iter().map(|m| m.delta).sum();
        if net < 0 {
            outs.push((isin.clone(), -net, rows.clone()));
        } else if net > 0 {
            ins.push((isin.clone(), net, rows.clone()));
        }
    }

    if !outs.is_empty() && !ins.is_empty() {
        let cash: i64 = group.iter().map(|m| m.cash).sum();
        for (isin, _, _) in outs.iter().chain(ins.iter()) {
            b.warn(isin, format!("Corporate action on {date}: cost basis moved between instruments."));
        }
        if ins.len() > 1 {
            for (isin, _, _) in &ins {
                b.warn(isin, format!("Exchange on {date} into several instruments: cost basis split by number of units."));
            }
        }
        if cash != 0 {
            for (isin, _, _) in &outs {
                b.warn(isin, format!("Exchange on {date} included a cash amount, which is not modelled."));
            }
        }
        b.events.push(PEvent::Exchange {
            year,
            outs: outs.iter().map(|(i, q, _)| (i.clone(), *q as i128)).collect(),
            ins: ins.iter().map(|(i, q, _)| (i.clone(), *q as i128)).collect(),
        });
        return;
    }

    for (isin, q, rows) in ins {
        let cash: i64 = rows.iter().map(|m| m.cash).sum();
        let manual: Option<i64> =
            rows.iter().filter_map(|m| ledger.transfer_costs.get(&m.tx.key)).copied().reduce(|a, c| a + c);
        let pv: Option<i64> = rows.iter().filter_map(|m| m.tx.purchase_value).reduce(|a, c| a + c);
        let split = has_word(&rows, "SPLIT");
        let rights = has_word(&rows, "TILD") || has_word(&rows, "RETTER");
        let trade = if cash < 0 {
            Trade::Buy { qty: q as i128, amount: (-cash) as i128 }
        } else if let Some(c) = manual {
            Trade::Buy { qty: q as i128, amount: c as i128 }
        } else if let (Some(c), false) = (pv, split) {
            Trade::Buy { qty: q as i128, amount: c.unsigned_abs() as i128 }
        } else {
            // Transfers in without a cost are listed in `cost_needed` (shown with an
            // input on the holding), so no separate warning is needed.
            Trade::Adjust { qty: q as i128 }
        };
        if !split && !rights && cash >= 0 && pv.is_none() {
            for m in &rows {
                if m.delta > 0 {
                    b.cost_needed.push(CostNeed {
                        key: m.tx.key.clone(),
                        date: date.clone(),
                        isin: isin.clone(),
                        qty: m.delta,
                        raw_type: m.tx.raw_type.clone(),
                        cost: ledger.transfer_costs.get(&m.tx.key).copied(),
                    });
                }
            }
        }
        b.events.push(PEvent::Trade { isin, year, trade });
    }

    for (isin, q, rows) in outs {
        let cash: i64 = rows.iter().map(|m| m.cash).sum();
        if cash > 0 {
            b.events.push(PEvent::Trade { isin, year, trade: Trade::Sell { qty: q as i128, amount: cash as i128 } });
        } else if has_word(&rows, "SPLIT") {
            b.events.push(PEvent::Trade { isin, year, trade: Trade::Adjust { qty: -(q as i128) } });
        } else {
            b.warn(&isin, format!(
                "Units left this account on {date} without a sale. Their average cost was removed and no gain was realised."
            ));
            b.left_at_cost.insert(isin.clone());
            b.events.push(PEvent::Exchange { year, outs: vec![(isin, q as i128)], ins: vec![] });
        }
    }
}

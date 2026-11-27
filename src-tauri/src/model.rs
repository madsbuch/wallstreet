//! Port of the Lean tax model in `lean/Wallstreet/Model.lean`.
//!
//! **Do not change the semantics here without changing the Lean model first.** Every
//! function mirrors a Lean definition with the same name. Agreement is checked by
//! `tests/lean_conformance.rs`, which runs random scenarios through both
//! implementations.
//!
//! Units: `Money` is øre, `Qty` is micro-units, and division is Euclidean, as in
//! Lean's `Int./`.

use serde::{Deserialize, Serialize};

pub type Money = i128;
pub type Qty = i128;

/// Micro-units per whole unit. Lean: `qtyScale`.
// Spec: MOD-1
pub const QTY_SCALE: i128 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Regime {
    Realisation,
    Lager,
}

/// Lean: `Trade`. `amount` is the total cash in øre including fees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trade {
    Buy { qty: Qty, amount: Money },
    Sell { qty: Qty, amount: Money },
    Dividend { amount: Money },
    Adjust { qty: Qty },
}

/// Lean: `Pool`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pool {
    pub qty: Qty,
    pub cost: Money,
}

impl Pool {
    pub const EMPTY: Pool = Pool { qty: 0, cost: 0 };

    /// Lean: `Pool.costOf` (gennemsnitsmetoden).
    // Spec: REA-1, REA-2
    pub fn cost_of(&self, q: Qty) -> Money {
        if self.qty <= q {
            self.cost
        } else {
            (self.cost * q).div_euclid(self.qty)
        }
    }

    /// Lean: `Pool.buy`.
    pub fn buy(&self, q: Qty, amount: Money) -> Pool {
        Pool { qty: self.qty + q, cost: self.cost + amount }
    }

    /// Lean: `Pool.sell`.
    pub fn sell(&self, q: Qty) -> Pool {
        Pool { qty: self.qty - q, cost: self.cost - self.cost_of(q) }
    }

    /// Lean: `Pool.adjust`.
    // Spec: CA-5
    pub fn adjust(&self, q: Qty) -> Pool {
        Pool { qty: self.qty + q, cost: self.cost }
    }
}

/// Lean: `marketValue`.
// Spec: MOD-4
pub fn market_value(q: Qty, price: Money) -> Money {
    (q * price).div_euclid(QTY_SCALE)
}

/// Lean: `Acc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Acc {
    pub pool: Pool,
    pub realised: Money,
    pub purchases: Money,
    pub proceeds: Money,
    pub dividends: Money,
}

impl Acc {
    /// Lean: `Acc.start`.
    pub fn start(p: Pool) -> Acc {
        Acc { pool: p, realised: 0, purchases: 0, proceeds: 0, dividends: 0 }
    }
}

/// Lean: `step`.
// Spec: REA-4
pub fn step(a: Acc, t: &Trade) -> Acc {
    match *t {
        Trade::Buy { qty, amount } => Acc {
            pool: a.pool.buy(qty, amount),
            purchases: a.purchases + amount,
            ..a
        },
        Trade::Sell { qty, amount } => Acc {
            pool: a.pool.sell(qty),
            proceeds: a.proceeds + amount,
            realised: a.realised + (amount - a.pool.cost_of(qty)),
            ..a
        },
        Trade::Dividend { amount } => Acc { dividends: a.dividends + amount, ..a },
        Trade::Adjust { qty } => Acc { pool: a.pool.adjust(qty), ..a },
    }
}

/// Lean: `runTrades`.
pub fn run_trades<'a>(p: Pool, ts: impl IntoIterator<Item = &'a Trade>) -> Acc {
    ts.into_iter().fold(Acc::start(p), step)
}

/// Lean: `growth`.
// Spec: RET-1
pub fn growth(v_start: Money, v_end: Money, a: &Acc) -> Money {
    v_end + a.proceeds - v_start - a.purchases
}

/// Lean: `lagerGain`.
// Spec: LAG-1
pub fn lager_gain(v_start: Money, v_end: Money, a: &Acc) -> Money {
    growth(v_start, v_end, a)
}

/// Lean: `Instrument`. Trades are chronological and tagged with their year.
#[derive(Debug, Clone)]
pub struct Instrument {
    pub regime: Regime,
    pub trades: Vec<(i32, Trade)>,
    pub prices: Vec<(i32, Money)>,
}

/// Lean: `YearResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YearResult {
    pub year: i32,
    pub pool: Pool,
    pub purchases: Money,
    pub proceeds: Money,
    pub realised: Money,
    pub dividends: Money,
    pub value_start: Option<Money>,
    pub value_end: Option<Money>,
    pub lager: Option<Money>,
    pub unrealised_end: Option<Money>,
}

/// Lean: `valueAt`. Uses the first price for the year, like `List.lookup`.
// Spec: MOD-5, MOD-6
pub fn value_at(prices: &[(i32, Money)], y: i32, q: Qty) -> Option<Money> {
    if q == 0 {
        Some(0)
    } else {
        prices.iter().find(|(py, _)| *py == y).map(|(_, p)| market_value(q, *p))
    }
}

/// Lean: `analyseYear`.
// Spec: LAG-2, REA-5, REA-6
pub fn analyse_year(i: &Instrument, y: i32, p: Pool) -> YearResult {
    let a = run_trades(p, i.trades.iter().filter(|(ty, _)| *ty == y).map(|(_, t)| t));
    let v_start = value_at(&i.prices, y - 1, p.qty);
    let v_end = value_at(&i.prices, y, a.pool.qty);
    let base = YearResult {
        year: y,
        pool: a.pool,
        purchases: a.purchases,
        proceeds: a.proceeds,
        realised: 0,
        dividends: a.dividends,
        value_start: v_start,
        value_end: v_end,
        lager: Some(0),
        unrealised_end: Some(0),
    };
    match i.regime {
        Regime::Realisation => YearResult {
            realised: a.realised,
            unrealised_end: v_end.map(|e| e - a.pool.cost),
            ..base
        },
        Regime::Lager => YearResult {
            lager: v_start.zip(v_end).map(|(s, e)| lager_gain(s, e, &a)),
            ..base
        },
    }
}

/// Lean: `analyse`. `years` must be ascending and consecutive.
pub fn analyse(i: &Instrument, years: impl IntoIterator<Item = i32>) -> Vec<YearResult> {
    let mut pool = Pool::EMPTY;
    years
        .into_iter()
        .map(|y| {
            let r = analyse_year(i, y, pool);
            pool = r.pool;
            r
        })
        .collect()
}

/// Lean: `PEvent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PEvent {
    Trade { isin: String, year: i32, trade: Trade },
    Exchange { year: i32, outs: Vec<(String, Qty)>, ins: Vec<(String, Qty)> },
}

/// Lean: `alloc`. Splits cost `c` over legs by quantity; the last leg takes the
/// remainder.
// Spec: CA-4
pub fn alloc(c: Money, total: Qty, legs: &[(String, Qty)]) -> Vec<(String, Qty, Money)> {
    let mut out = Vec::with_capacity(legs.len());
    let (mut c, mut total) = (c, total);
    for (k, (i, q)) in legs.iter().enumerate() {
        if k + 1 == legs.len() {
            out.push((i.clone(), *q, c));
        } else {
            let share = if total == 0 { 0 } else { (c * q).div_euclid(total) };
            out.push((i.clone(), *q, share));
            c -= share;
            total -= q;
        }
    }
    out
}

/// Lean: `Pools` + `RState`. Lookup order does not matter: there is one pool per
/// ISIN.
#[derive(Debug, Default)]
struct RState {
    pools: std::collections::HashMap<String, Pool>,
    out: Vec<(String, i32, Trade)>,
}

impl RState {
    fn get(&self, i: &str) -> Pool {
        self.pools.get(i).copied().unwrap_or(Pool::EMPTY)
    }

    /// Lean: `RState.apply`.
    fn apply(&mut self, i: &str, y: i32, t: Trade) {
        let p = step(Acc::start(self.get(i)), &t).pool;
        self.pools.insert(i.to_string(), p);
        self.out.push((i.to_string(), y, t));
    }
}

/// Lean: `resolve` (with `resolveEvent` and `takeOut`). Turns portfolio events into
/// per-instrument trades, in order.
// Spec: CA-3
pub fn resolve(events: &[PEvent]) -> Vec<(String, i32, Trade)> {
    let mut s = RState::default();
    for e in events {
        match e {
            PEvent::Trade { isin, year, trade } => s.apply(isin, *year, *trade),
            PEvent::Exchange { year, outs, ins } => {
                let mut cost: Money = 0;
                for (i, q) in outs {
                    let c = s.get(i).cost_of(*q);
                    s.apply(i, *year, Trade::Sell { qty: *q, amount: c });
                    cost += c;
                }
                let total: Qty = ins.iter().map(|(_, q)| *q).sum();
                for (i, q, c) in alloc(cost, total, ins) {
                    s.apply(&i, *year, Trade::Buy { qty: q, amount: c });
                }
            }
        }
    }
    s.out
}

/// Lean: `analysePortfolio`. `instruments` gives the output order.
pub fn analyse_portfolio(
    events: &[PEvent],
    instruments: &[(String, Regime)],
    prices: &std::collections::HashMap<String, Vec<(i32, Money)>>,
    years: &[i32],
) -> Vec<(String, Vec<YearResult>)> {
    let trades = resolve(events);
    instruments
        .iter()
        .map(|(isin, regime)| {
            let inst = Instrument {
                regime: *regime,
                trades: trades.iter().filter(|(i, _, _)| i == isin).map(|(_, y, t)| (*y, *t)).collect(),
                prices: prices.get(isin).cloned().unwrap_or_default(),
            };
            (isin.clone(), analyse(&inst, years.iter().copied()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(regime: Regime) -> Instrument {
        Instrument {
            regime,
            trades: vec![
                (2023, Trade::Buy { qty: 10 * QTY_SCALE, amount: 100_000 }),
                (2024, Trade::Sell { qty: 4 * QTY_SCALE, amount: 50_000 }),
            ],
            prices: vec![(2023, 12_000), (2024, 15_000)],
        }
    }

    // Spec: REA-1, REA-4
    #[test]
    fn realisation_example() {
        let r = analyse(&sample(Regime::Realisation), 2023..=2025);
        assert_eq!(r[1].realised, 10_000);
        assert_eq!(r[1].unrealised_end, Some(30_000));
        assert_eq!(r[2].value_end, None);
    }

    // Spec: LAG-1, LAG-2
    #[test]
    fn lager_example() {
        let r = analyse(&sample(Regime::Lager), 2023..=2025);
        assert_eq!(r[0].lager, Some(20_000));
        assert_eq!(r[1].lager, Some(20_000));
        assert_eq!(r[2].lager, None);
    }

    // Spec: CA-3, CA-5
    #[test]
    fn exchange_moves_cost_then_split() {
        let events = vec![
            PEvent::Trade { isin: "OLD".into(), year: 2023, trade: Trade::Buy { qty: 10 * QTY_SCALE, amount: 100_000 } },
            PEvent::Exchange { year: 2024, outs: vec![("OLD".into(), 10 * QTY_SCALE)], ins: vec![("NEW".into(), 5 * QTY_SCALE)] },
            PEvent::Trade { isin: "NEW".into(), year: 2024, trade: Trade::Adjust { qty: 5 * QTY_SCALE } },
        ];
        let inst = vec![("OLD".to_string(), Regime::Realisation), ("NEW".to_string(), Regime::Realisation)];
        let r = analyse_portfolio(&events, &inst, &Default::default(), &[2023, 2024]);
        assert_eq!(r[0].1[1].pool, Pool::EMPTY);
        assert_eq!(r[0].1[1].realised, 0);
        assert_eq!(r[1].1[1].pool, Pool { qty: 10 * QTY_SCALE, cost: 100_000 });
    }

    // Spec: CA-4
    #[test]
    fn alloc_conserves() {
        let legs = vec![("A".to_string(), 3), ("B".to_string(), 3), ("C".to_string(), 3)];
        let a = alloc(100, 9, &legs);
        assert_eq!(a.iter().map(|l| l.2).sum::<i128>(), 100);
    }
}

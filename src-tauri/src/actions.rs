//! The changes a user can make from the screens, as one set of actions that the
//! screens' commands and the analyst both go through, with the same checks. Each
//! action knows the data it touches, so a snapshot of that data before and after
//! tells whether it would overwrite something and what undo must put back.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::db::Table;
use crate::ledger::{Classification, DepotKind, Ledger, MarketPrice, SymbolInfo};

// Spec: counsel.ACT-2, counsel.ACT-3, ANL-3
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Action {
    /// `price` in øre per whole unit; `None` removes it.
    SetPrice { isin: String, year: i32, price: Option<i64> },
    SetClassification { isin: String, classification: Option<Classification> },
    SetSymbol { isin: String, symbol: Option<String> },
    SetDepotKind { depot: String, kind: DepotKind },
    SetDepotLabel { depot: String, label: Option<String> },
    /// `rate` in micro-DKK per unit of `currency`; `None` removes it.
    SetFxRate { currency: String, year: i32, rate: Option<i64> },
    /// `cost` in øre; `None` removes it.
    SetTransferCost { key: String, cost: Option<i64> },
    UpdateMarketPrices,
    FetchFxRates,
}

/// What an action would do to the data as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Nothing: the data is that already.
    None,
    /// Adds or edits only what wasn't set: applies at once, with undo.
    Adds,
    /// Overwrites or removes what is set: proposed, applied once confirmed.
    Overwrites { lost: String },
}

fn opt<T: Serialize>(v: Option<&T>) -> Value {
    v.map(|v| serde_json::to_value(v).unwrap_or(Value::Null)).unwrap_or(Value::Null)
}

fn from<T: serde::de::DeserializeOwned>(v: &Value) -> Result<Option<T>, String> {
    if v.is_null() {
        return Ok(None);
    }
    serde_json::from_value(v.clone()).map(Some).map_err(|e| format!("Can't restore: {e}"))
}

fn kr(ore: i64) -> String {
    let sign = if ore < 0 { "-" } else { "" };
    format!("{sign}{}.{:02} kr", (ore / 100).abs(), (ore % 100).abs())
}

fn rate(micro: i64) -> String {
    format!("{:.4} DKK", micro as f64 / 1_000_000.0)
}

impl Action {
    /// The tables the action writes.
    pub fn tables(&self) -> &'static [Table] {
        match self {
            Action::SetPrice { .. } => &[Table::ManualPrices],
            Action::SetClassification { .. } => &[Table::Overrides],
            Action::SetSymbol { .. } => &[Table::Symbols, Table::MarketPrices],
            Action::SetDepotKind { .. } | Action::SetDepotLabel { .. } => &[Table::Depots],
            Action::SetFxRate { .. } => &[Table::ManualFx],
            Action::SetTransferCost { .. } => &[Table::TransferCosts],
            Action::UpdateMarketPrices => &[Table::Symbols, Table::MarketPrices],
            Action::FetchFxRates => &[Table::FxReference, Table::FxFetched],
        }
    }

    /// Whether it fetches from the network, rather than changing the ledger itself.
    pub fn fetches(&self) -> bool {
        matches!(self, Action::UpdateMarketPrices | Action::FetchFxRates)
    }

    /// The action with its values tidied as the screens tidy them, and checked.
    pub fn normalized(self) -> Result<Action, String> {
        let isin_ok = |isin: &str| {
            if isin.trim().is_empty() {
                Err("An ISIN is needed.".to_string())
            } else {
                Ok(isin.trim().to_uppercase())
            }
        };
        Ok(match self {
            Action::SetPrice { isin, year, price } => {
                if price.is_some_and(|p| p < 0) {
                    return Err("A price can't be negative.".into());
                }
                Action::SetPrice { isin: isin_ok(&isin)?, year, price }
            }
            Action::SetClassification { isin, classification } => Action::SetClassification { isin: isin_ok(&isin)?, classification },
            Action::SetSymbol { isin, symbol } => Action::SetSymbol {
                isin: isin_ok(&isin)?,
                symbol: symbol.map(|s| s.trim().to_uppercase()).filter(|s| !s.is_empty()),
            },
            Action::SetDepotLabel { depot, label } => Action::SetDepotLabel { depot, label: label.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) },
            Action::SetFxRate { currency, year, rate } => Action::SetFxRate {
                currency: currency.trim().to_uppercase(),
                year,
                rate: rate.filter(|r| *r > 0),
            },
            a => a,
        })
    }

    /// The data the action touches, as it is in `l`.
    pub fn snapshot(&self, l: &Ledger) -> Value {
        match self {
            Action::SetPrice { isin, year, .. } => json!({
                "price": opt(l.prices.get(isin).and_then(|m| m.get(year))),
                "note": opt(l.price_notes.get(isin).and_then(|m| m.get(year))),
            }),
            Action::SetClassification { isin, .. } => opt(l.overrides.get(isin)),
            Action::SetSymbol { isin, .. } => json!({
                "symbol": opt(l.symbols.get(isin)),
                "market": opt(l.market_prices.get(isin)),
            }),
            Action::SetDepotKind { depot, .. } => opt(l.depot_kinds.get(depot)),
            Action::SetDepotLabel { depot, .. } => opt(l.depot_labels.get(depot)),
            Action::SetFxRate { currency, year, .. } => opt(l.fx_rates.get(currency).and_then(|m| m.get(year))),
            Action::SetTransferCost { key, .. } => opt(l.transfer_costs.get(key)),
            Action::UpdateMarketPrices => json!({
                "symbols": l.symbols,
                "market": l.market_prices,
                "updatedAt": l.market_updated_at,
            }),
            Action::FetchFxRates => json!({ "reference": l.fx_reference, "fetched": l.fx_fetched }),
        }
    }

    /// Put the data the action touches back to `snap`.
    pub fn restore(&self, l: &mut Ledger, snap: &Value) -> Result<(), String> {
        fn put<K: Ord, V>(m: &mut BTreeMap<K, V>, k: K, v: Option<V>) {
            match v {
                Some(v) => m.insert(k, v),
                None => m.remove(&k),
            };
        }
        match self {
            Action::SetPrice { isin, year, .. } => {
                let prices = l.prices.entry(isin.clone()).or_default();
                put(prices, *year, from(&snap["price"])?);
                if prices.is_empty() {
                    l.prices.remove(isin);
                }
                let notes = l.price_notes.entry(isin.clone()).or_default();
                put(notes, *year, from(&snap["note"])?);
                if notes.is_empty() {
                    l.price_notes.remove(isin);
                }
            }
            Action::SetClassification { isin, .. } => put(&mut l.overrides, isin.clone(), from(snap)?),
            Action::SetSymbol { isin, .. } => {
                put(&mut l.symbols, isin.clone(), from::<SymbolInfo>(&snap["symbol"])?);
                put(&mut l.market_prices, isin.clone(), from::<BTreeMap<i32, MarketPrice>>(&snap["market"])?);
            }
            Action::SetDepotKind { depot, .. } => put(&mut l.depot_kinds, depot.clone(), from(snap)?),
            Action::SetDepotLabel { depot, .. } => put(&mut l.depot_labels, depot.clone(), from(snap)?),
            Action::SetFxRate { currency, year, .. } => {
                let m = l.fx_rates.entry(currency.clone()).or_default();
                put(m, *year, from(snap)?);
                if m.is_empty() {
                    l.fx_rates.remove(currency);
                }
            }
            Action::SetTransferCost { key, .. } => put(&mut l.transfer_costs, key.clone(), from(snap)?),
            Action::UpdateMarketPrices => {
                l.symbols = from(&snap["symbols"])?.unwrap_or_default();
                l.market_prices = from(&snap["market"])?.unwrap_or_default();
                l.market_updated_at = from(&snap["updatedAt"])?;
            }
            Action::FetchFxRates => {
                l.fx_reference = from(&snap["reference"])?.unwrap_or_default();
                l.fx_fetched = from(&snap["fetched"])?.unwrap_or_default();
            }
        }
        Ok(())
    }

    /// Make the change in `l`. The fetching actions run elsewhere (they need the
    /// network); here they are an error.
    pub fn apply(&self, l: &mut Ledger) -> Result<(), String> {
        match self {
            // Spec: PRC-9
            Action::SetPrice { isin, year, price } => {
                // A price typed by hand no longer comes from a statement.
                if let Some(m) = l.price_notes.get_mut(isin) {
                    m.remove(year);
                    if m.is_empty() {
                        l.price_notes.remove(isin);
                    }
                }
                let m = l.prices.entry(isin.clone()).or_default();
                match price {
                    Some(p) => {
                        m.insert(*year, *p);
                    }
                    None => {
                        m.remove(year);
                        if m.is_empty() {
                            l.prices.remove(isin);
                        }
                    }
                }
            }
            // Spec: MOD-3
            Action::SetClassification { isin, classification } => {
                match classification {
                    Some(c) => l.overrides.insert(isin.clone(), *c),
                    None => l.overrides.remove(isin),
                };
            }
            // Spec: PRC-4
            Action::SetSymbol { isin, symbol } => {
                // Market prices for the old symbol go, so the next update fetches them anew.
                l.market_prices.remove(isin);
                match symbol {
                    Some(s) => {
                        l.symbols.insert(isin.clone(), SymbolInfo { symbol: s.clone(), manual: true, exchange: String::new(), currency: String::new(), name: String::new() });
                    }
                    None => {
                        l.symbols.remove(isin);
                    }
                }
            }
            // Spec: ACC-1
            Action::SetDepotKind { depot, kind } => {
                if *kind == DepotKind::default() {
                    l.depot_kinds.remove(depot);
                } else {
                    l.depot_kinds.insert(depot.clone(), *kind);
                }
            }
            Action::SetDepotLabel { depot, label } => {
                match label {
                    Some(s) => l.depot_labels.insert(depot.clone(), s.clone()),
                    None => l.depot_labels.remove(depot),
                };
            }
            // Spec: FX-1
            Action::SetFxRate { currency, year, rate } => {
                let m = l.fx_rates.entry(currency.clone()).or_default();
                match rate {
                    Some(r) => {
                        m.insert(*year, *r);
                    }
                    None => {
                        m.remove(year);
                        if m.is_empty() {
                            l.fx_rates.remove(currency);
                        }
                    }
                }
            }
            // Spec: CA-7
            Action::SetTransferCost { key, cost } => {
                if cost.is_some_and(|c| c < 0) {
                    return Err("A cost can't be negative.".into());
                }
                match cost {
                    Some(c) => l.transfer_costs.insert(key.clone(), *c),
                    None => l.transfer_costs.remove(key),
                };
            }
            Action::UpdateMarketPrices | Action::FetchFxRates => return Err("This action fetches from the network.".into()),
        }
        Ok(())
    }

    /// What the action would do to the data as it is.
    // Spec: counsel.ACT-5, counsel.ACT-6, ANL-4
    pub fn effect(&self, l: &Ledger) -> Effect {
        let before = self.snapshot(l);
        if self.fetches() {
            return Effect::Adds;
        }
        let mut after = l.clone();
        if self.apply(&mut after).is_err() {
            return Effect::Adds;
        }
        if self.snapshot(&after) == before {
            return Effect::None;
        }
        let lost = match self {
            Action::SetPrice { year, price, .. } => match (before["price"].as_i64(), before["note"].as_str()) {
                (Some(p), Some(note)) if *price == Some(p) => Some(format!("where the {year} price came from (\"{note}\")")),
                (Some(p), _) => Some(format!("the {year} price of {} per unit", kr(p))),
                _ => None,
            },
            Action::SetClassification { .. } => before.as_str().map(|c| format!("the classification set by hand ({c})")),
            Action::SetSymbol { .. } => {
                let symbol = before["symbol"]["symbol"].as_str().map(|s| format!("the symbol {s}"));
                let years = before["market"].as_object().map(|m| m.len()).unwrap_or(0);
                let market = (years > 0).then(|| format!("{years} fetched market price{}", if years == 1 { "" } else { "s" }));
                match (symbol, market) {
                    (None, None) => None,
                    (a, b) => Some([a, b].into_iter().flatten().collect::<Vec<_>>().join(" and ")),
                }
            }
            Action::SetDepotKind { .. } => before.as_str().map(|k| format!("the depot's type ({k})")),
            Action::SetDepotLabel { .. } => before.as_str().map(|s| format!("the depot's name \"{s}\"")),
            Action::SetFxRate { currency, year, .. } => before.as_i64().map(|r| format!("the {year} rate of {} per {currency}", rate(r))),
            Action::SetTransferCost { .. } => before.as_i64().map(|c| format!("the cost of {}", kr(c))),
            Action::UpdateMarketPrices | Action::FetchFxRates => None,
        };
        match lost {
            Some(lost) => Effect::Overwrites { lost },
            None => Effect::Adds,
        }
    }

    /// The change in plain words.
    pub fn summary(&self, l: &Ledger) -> String {
        let name = |isin: &str| {
            l.transactions
                .values()
                .find(|t| t.isin == isin)
                .map(|t| format!("{} ({isin})", t.name))
                .unwrap_or_else(|| isin.to_string())
        };
        let depot = |d: &str| l.depot_labels.get(d).map(|lab| format!("{lab} ({d})")).unwrap_or_else(|| format!("depot {d}"));
        match self {
            Action::SetPrice { isin, year, price: Some(p) } => format!("Set the {year} price of {} to {} per unit", name(isin), kr(*p)),
            Action::SetPrice { isin, year, price: None } => format!("Remove the {year} price of {}", name(isin)),
            Action::SetClassification { isin, classification: Some(c) } => {
                format!("Classify {} as {}", name(isin), serde_json::to_value(c).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default())
            }
            Action::SetClassification { isin, classification: None } => format!("Remove the classification set by hand for {}", name(isin)),
            Action::SetSymbol { isin, symbol: Some(s) } => format!("Use the symbol {s} for {}", name(isin)),
            Action::SetSymbol { isin, symbol: None } => format!("Remove the symbol for {}", name(isin)),
            Action::SetDepotKind { depot: d, kind } => format!("Make {} a {}", depot(d), kind.label()),
            Action::SetDepotLabel { depot: d, label: Some(s) } => format!("Name {} \"{s}\"", depot(d)),
            Action::SetDepotLabel { depot: d, label: None } => format!("Remove the name of {}", depot(d)),
            Action::SetFxRate { currency, year, rate: Some(r) } => format!("Set the {year} rate for {currency} to {}", rate_text(*r)),
            Action::SetFxRate { currency, year, rate: None } => format!("Remove the {year} rate for {currency}"),
            Action::SetTransferCost { key, cost: Some(c) } => format!("Set the cost of transfer {key} to {}", kr(*c)),
            Action::SetTransferCost { key, cost: None } => format!("Remove the cost of transfer {key}"),
            Action::UpdateMarketPrices => "Update market prices".into(),
            Action::FetchFxRates => "Fetch exchange rates".into(),
        }
    }

    /// Where in the app the change shows.
    pub fn path(&self, l: &Ledger) -> Option<String> {
        match self {
            Action::SetPrice { isin, .. } | Action::SetClassification { isin, .. } | Action::SetSymbol { isin, .. } => Some(format!("/holdings/{isin}")),
            Action::SetTransferCost { key, .. } => Some(l.transactions.get(key).map(|t| format!("/holdings/{}", t.isin)).unwrap_or_else(|| "/holdings".into())),
            Action::UpdateMarketPrices => Some("/holdings".into()),
            Action::SetDepotKind { .. } | Action::SetDepotLabel { .. } | Action::SetFxRate { .. } | Action::FetchFxRates => Some("/data".into()),
        }
    }
}

fn rate_text(micro: i64) -> String {
    rate(micro)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ledger() -> Ledger {
        let mut l = Ledger::default();
        l.prices.insert("X".into(), BTreeMap::from([(2022, 30_864)]));
        l.price_notes.insert("X".into(), BTreeMap::from([(2022, "From a.pdf".to_string())]));
        l
    }

    // Spec: counsel.ACT-5, counsel.ACT-6, ANL-4
    #[test]
    fn adding_applies_and_overwriting_is_proposed() {
        let l = ledger();
        let add = Action::SetPrice { isin: "X".into(), year: 2023, price: Some(31_000) };
        assert_eq!(add.effect(&l), Effect::Adds);
        let over = Action::SetPrice { isin: "X".into(), year: 2022, price: Some(31_000) };
        assert!(matches!(over.effect(&l), Effect::Overwrites { lost } if lost.contains("308.64 kr")));
        let remove = Action::SetPrice { isin: "X".into(), year: 2022, price: None };
        assert!(matches!(remove.effect(&l), Effect::Overwrites { .. }));
        let same = Action::SetPrice { isin: "X".into(), year: 2022, price: Some(30_864) };
        // The same price typed again only drops where it came from; that is still asked.
        assert!(matches!(same.effect(&l), Effect::Overwrites { lost } if lost.contains("a.pdf")));
        let nothing = Action::SetFxRate { currency: "EUR".into(), year: 2022, rate: None };
        assert_eq!(nothing.effect(&l), Effect::None);
    }

    // Spec: counsel.ACT-7
    #[test]
    fn restore_puts_back_exactly_what_was_there() {
        let mut l = ledger();
        let a = Action::SetPrice { isin: "X".into(), year: 2022, price: Some(1) };
        let before = a.snapshot(&l);
        a.apply(&mut l).unwrap();
        assert_ne!(a.snapshot(&l), before);
        a.restore(&mut l, &before).unwrap();
        assert_eq!(serde_json::to_value(&l).unwrap(), serde_json::to_value(ledger()).unwrap());

        let s = Action::SetSymbol { isin: "X".into(), symbol: Some("SXRT.DE".into()) };
        let before = s.snapshot(&l);
        s.apply(&mut l).unwrap();
        s.restore(&mut l, &before).unwrap();
        assert!(!l.symbols.contains_key("X"));
    }

    #[test]
    fn actions_are_checked_and_tidied() {
        assert!(Action::SetPrice { isin: "x".into(), year: 2022, price: Some(-1) }.normalized().is_err());
        assert_eq!(
            Action::SetSymbol { isin: " ie00b4l5y983".into(), symbol: Some(" eunl.de ".into()) }.normalized().unwrap(),
            Action::SetSymbol { isin: "IE00B4L5Y983".into(), symbol: Some("EUNL.DE".into()) }
        );
        let a: Action = serde_json::from_value(json!({"action": "setFxRate", "currency": "eur", "year": 2024, "rate": 7460000})).unwrap();
        assert!(matches!(a.normalized().unwrap(), Action::SetFxRate { currency, .. } if currency == "EUR"));
    }
}

//! Accounts: how depots are grouped for analysis.
//!
//! * `frit`: every depot of kind `Frit`, pooled.
//! * one account per depot of any other kind (except `Excluded`), with the depot
//!   number as its id.

use serde::Serialize;

use crate::ledger::{DepotKind, Ledger};

pub const FRIT_ID: &str = "frit";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub kind: DepotKind,
    pub label: String,
    pub depots: Vec<String>,
    pub transaction_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DepotInfo {
    pub depot: String,
    pub kind: DepotKind,
    pub label: Option<String>,
    pub transaction_count: usize,
}

fn count(ledger: &Ledger, depots: &[String]) -> usize {
    ledger.transactions.values().filter(|t| depots.contains(&t.depot)).count()
}

pub fn depots(ledger: &Ledger) -> Vec<DepotInfo> {
    ledger
        .depots()
        .into_iter()
        .map(|d| DepotInfo {
            kind: ledger.depot_kind(&d),
            label: ledger.depot_labels.get(&d).cloned(),
            transaction_count: count(ledger, std::slice::from_ref(&d)),
            depot: d,
        })
        .collect()
}

// Spec: ACC-2, ACC-3, ACC-5
pub fn accounts(ledger: &Ledger) -> Vec<Account> {
    let all = ledger.depots();
    let frit: Vec<String> = all.iter().filter(|d| ledger.depot_kind(d) == DepotKind::Frit).cloned().collect();
    let mut out = Vec::new();
    if !frit.is_empty() {
        out.push(Account {
            id: FRIT_ID.into(),
            kind: DepotKind::Frit,
            label: if frit.len() == 1 {
                ledger.depot_labels.get(&frit[0]).cloned().unwrap_or_else(|| "Frit depot".into())
            } else {
                format!("Frit depot ({} depots)", frit.len())
            },
            transaction_count: count(ledger, &frit),
            depots: frit,
        });
    }
    for d in all {
        let kind = ledger.depot_kind(&d);
        if kind == DepotKind::Frit || kind == DepotKind::Excluded {
            continue;
        }
        out.push(Account {
            id: d.clone(),
            kind,
            label: ledger.depot_labels.get(&d).cloned().unwrap_or_else(|| format!("{} {d}", kind.label())),
            transaction_count: count(ledger, std::slice::from_ref(&d)),
            depots: vec![d],
        });
    }
    out
}

pub fn find(ledger: &Ledger, id: &str) -> Option<Account> {
    accounts(ledger).into_iter().find(|a| a.id == id)
}

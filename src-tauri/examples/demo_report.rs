//! Headless demo: builds a ledger from the synthetic Nordnet fixture with made-up
//! year-end prices, and prints `{ status, reports, transactions }` as JSON, with
//! one report per account.
//!
//!     cargo run --example demo_report > demo.json
//!
//! Useful for working on the UI without the Tauri shell, and as an end-to-end smoke
//! test of parsing, corporate actions, FX, classification and the model. It only
//! writes to stdout: never to an app data directory.
// Spec: keel.TYP-5
#![forbid(unsafe_code)]


use std::collections::BTreeMap;

use wallstreet_lib::accounts;
use wallstreet_lib::analysis::build_report;
use wallstreet_lib::ledger::{Classification, DepotKind, Ledger, MarketPrice, SymbolInfo};
use wallstreet_lib::nordnet;
use wallstreet_lib::positivliste::{PositivEntry, Positivliste};

fn main() {
    let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/nordnet-sample.csv")).unwrap();
    let parsed = nordnet::parse(&bytes).unwrap();
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);

    let mut l = Ledger::default();
    l.merge(parsed.transactions);
    l.positivliste = Some(Positivliste {
        source_file: "ABIS-liste-2026.xlsx".into(),
        imported_at_unix: 1_764_000_000,
        entries: BTreeMap::from([("IE00B4L5Y983".into(), PositivEntry { name: "iShares Core MSCI World".into() })]),
    });
    l.overrides.insert("DK0060446896".into(), Classification::LagerKapital);
    l.overrides.insert("DK0060999991".into(), Classification::LagerKapital);
    l.depot_kinds.insert("87654321".into(), DepotKind::Aktiesparekonto);
    l.depot_kinds.insert("55554444".into(), DepotKind::Ratepension);
    l.depot_labels.insert("55554444".into(), "Ratepension (Nordnet)".into());

    let kr = |v: f64| (v * 100.0).round() as i64;
    let prices: &[(&str, &[(i32, f64)])] = &[
        ("DK0062498333", &[(2021, 760.0), (2022, 940.0), (2023, 700.0), (2024, 590.0), (2025, 340.0), (2026, 310.0)]),
        ("DK0061539921", &[(2024, 110.0), (2025, 95.0), (2026, 120.0)]),
        ("IE00B4L5Y983", &[(2021, 600.0), (2022, 520.0), (2023, 610.0), (2024, 720.0), (2025, 760.0), (2026, 800.0)]),
        ("US0378331005", &[(2022, 900.0), (2023, 1300.0), (2024, 1500.0), (2025, 1700.0), (2026, 1800.0)]),
        ("DK0060446896", &[(2023, 102.5), (2024, 105.0), (2025, 106.8), (2026, 108.1)]),
        
        ("DK0060999991", &[(2024, 200.0), (2026, 255.0)]), // 2025 left out: shows an incomplete year
    ];
    for (isin, ps) in prices {
        l.prices.insert(isin.to_string(), ps.iter().map(|(y, p)| (*y, kr(*p))).collect());
    }
    // iShares: market prices from "Yahoo" (EUR on Xetra), with 2024 overridden by hand.
    let ishares = "IE00B4L5Y983".to_string();
    l.prices.insert(ishares.clone(), BTreeMap::from([(2024, kr(722.0))]));
    l.symbols.insert(ishares.clone(), SymbolInfo {
        symbol: "EUNL.DE".into(),
        exchange: "XETRA".into(),
        currency: "EUR".into(),
        name: "iShares Core MSCI World UCITS ETF USD (Acc)".into(),
        manual: false,
    });
    let eur = [(2021, 80.43, 7.4365, "2021-12-30"), (2022, 69.88, 7.4365, "2022-12-30"), (2023, 82.01, 7.4529, "2023-12-29"),
               (2024, 96.80, 7.4578, "2024-12-30"), (2025, 101.90, 7.4610, "2025-12-30"), (2026, 107.25, 7.4590, "2026-11-26")];
    l.market_prices.insert(ishares, eur.iter().map(|(y, p, fx, d)| (*y, MarketPrice {
        price: (p * fx * 100.0_f64).round() as i64, native: *p, currency: "EUR".into(), fx: *fx, date: d.to_string(), symbol: "EUNL.DE".into(),
    })).collect());
    l.market_updated_at = Some(1_795_640_402);

    let reports: BTreeMap<String, _> =
        accounts::accounts(&l).iter().map(|a| (a.id.clone(), build_report(&l, a))).collect();
    let mut txs: Vec<_> = l.transactions.values().cloned().collect();
    txs.sort_by(|a, b| (&b.trade_date, &b.key).cmp(&(&a.trade_date, &a.key)));
    let out = serde_json::json!({
        "status": {
            "transactionCount": l.transactions.len(),
            "accounts": accounts::accounts(&l),
            "depots": accounts::depots(&l),
            "imports": [],
            "positivliste": { "sourceFile": "ABIS-liste-2026.xlsx", "importedAtUnix": 1_764_000_000u64, "count": 1 },
            "marketUpdatedAt": l.market_updated_at,
            "dataPath": "~/Library/Application Support/dk.madsbuch.wallstreet/ledger.json",
        },
        "reports": reports,
        "transactions": txs,
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
}

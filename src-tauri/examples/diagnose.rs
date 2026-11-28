//! Read-only diagnosis of a ledger file: per account and year, which holdings
//! lack a price, and per holding its symbol and which years have market or manual
//! prices. Prints no amounts.
//!
//!     cargo run --example diagnose -- <path to wallstreet.sqlite or an old ledger.json>
//!     cargo run --example diagnose -- <path> --update
//!
//! `--update` first runs what "Update prices" does (Yahoo, OpenFIGI, ECB rates) on
//! the loaded copy, in memory only: the file is never written (a database is read
//! through a temporary copy).
// Spec: keel.TYP-5
#![forbid(unsafe_code)]


use std::collections::BTreeSet;

use wallstreet_lib::{accounts, analysis, db, fx, ledger::{current_year, Ledger}, market, rates, yahoo};

fn main() {
    let path = std::env::args().nth(1).expect("usage: diagnose <ledger.json>");
    let p = std::path::Path::new(&path);
    let mut l = if path.ends_with(".json") {
        Ledger::load_json(p).expect("readable ledger")
    } else {
        db::load_copy(p).expect("readable database").0
    };
    if std::env::args().any(|a| a == "--update") {
        let (fetched, fx_result) = tauri::async_runtime::block_on(async {
            let client = yahoo::Client::new().expect("http client");
            let fetched = market::fetch(&client, &market::needs(&l), &l.symbols, current_year(), market::now()).await;
            let mut wanted: BTreeSet<(String, i32)> = rates::ledger_needs(&l);
            wanted.extend(fetched.currency_years());
            let missing = rates::missing(&l, &wanted, current_year());
            (fetched, rates::fetch(&missing, &yahoo::civil_date(market::now(), 0)).await)
        });
        match fx_result {
            Ok(r) => rates::store(&mut l, r, 0),
            Err(e) => println!("ECB rates failed: {e}"),
        }
        for (isin, info) in fetched.symbols.clone() {
            if !l.symbols.get(&isin).is_some_and(|s| s.manual) {
                l.symbols.insert(isin, info);
            }
        }
        let (prices, price_failures) = market::price(&fetched, |cur, date| fx::reference_rate(&l.fx_reference, cur, date));
        for (isin, years) in prices {
            l.market_prices.entry(isin).or_default().extend(years);
        }
        for f in fetched.failures.iter().chain(&price_failures) {
            println!("update failed: {} [{}]: {}", f.name, f.isin, f.reason);
        }
    }
    println!("{} transactions, positivliste: {}", l.transactions.len(), l.positivliste.as_ref().map(|p| p.entries.len()).unwrap_or(0));
    for a in accounts::accounts(&l) {
        let r = analysis::build_report(&l, &a);
        println!("\n== {} ({:?}, depots {:?})", a.label, a.kind, a.depots);
        for y in &r.years {
            if !y.missing_prices.is_empty() {
                let names: Vec<String> = y
                    .missing_prices
                    .iter()
                    .map(|i| format!("{} [{}]", r.instruments.iter().find(|x| &x.isin == i).map(|x| x.name.as_str()).unwrap_or(""), i))
                    .collect();
                println!("  {} missing: {}", y.year, names.join("; "));
            }
        }
        for i in &r.instruments {
            let held: Vec<i32> = i.years.iter().filter(|y| y.qty != 0).map(|y| y.year).collect();
            if held.is_empty() {
                continue;
            }
            let market: Vec<i32> = l.market_prices.get(&i.isin).map(|m| m.keys().copied().collect()).unwrap_or_default();
            let manual: Vec<i32> = l.prices.get(&i.isin).map(|m| m.keys().copied().collect()).unwrap_or_default();
            println!(
                "  {} [{}] {:?} sym={} held_at_year_end={:?} market={:?} manual={:?} warnings={}",
                i.name,
                i.isin,
                i.classification,
                i.symbol.as_ref().map(|s| format!("{}({},{})", s.symbol, s.exchange, s.currency)).unwrap_or("-".into()),
                held,
                market,
                manual,
                i.warnings.len()
            );
        }
    }
}

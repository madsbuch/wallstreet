//! Read-only diagnosis of a ledger file: per account and year, which holdings
//! lack a price, and per holding its symbol and which years have market or manual
//! prices. Prints no amounts.
//!
//!     cargo run --example diagnose -- <path to ledger.json>

use wallstreet_lib::{accounts, analysis, ledger::Ledger};

fn main() {
    let path = std::env::args().nth(1).expect("usage: diagnose <ledger.json>");
    let l = Ledger::load(std::path::Path::new(&path)).expect("readable ledger");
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

//! Live check of the Yahoo Finance integration, outside the app:
//!
//!     cargo run --example yahoo_probe -- IE00B4L5Y983 DK0062498333 US67066G1040
//!
//! For each ISIN: the symbol picked, and the DKK price per unit at each year end
//! since 2021 plus today. Sends only the ISINs (and the resulting symbols) to Yahoo.

use std::collections::BTreeMap;

use wallstreet_lib::ledger::current_year;
use wallstreet_lib::market::{self, Need};
use wallstreet_lib::yahoo::Client;

fn main() {
    let isins: Vec<String> = std::env::args().skip(1).collect();
    if isins.is_empty() {
        eprintln!("usage: yahoo_probe <ISIN>...");
        std::process::exit(2);
    }
    let needs: Vec<Need> = isins.iter().map(|i| Need { isin: i.clone(), name: i.clone(), first_year: 2021 }).collect();
    let out = tauri::async_runtime::block_on(async {
        let client = Client::new().expect("http client");
        market::update(&client, &needs, &BTreeMap::new(), current_year(), market::now()).await
    });
    for (isin, info) in &out.symbols {
        println!("{isin} → {} ({}, {}) {}", info.symbol, info.exchange, info.currency, info.name);
        for (y, p) in out.prices.get(isin).into_iter().flatten() {
            println!(
                "    {y}: {:>12.2} kr.  = {:.4} {} × {:.4} on {}",
                p.price as f64 / 100.0,
                p.native,
                p.currency,
                p.fx,
                p.date
            );
        }
    }
    for f in &out.failures {
        println!("FAILED {} {}: {}", f.isin, f.name, f.reason);
    }
}

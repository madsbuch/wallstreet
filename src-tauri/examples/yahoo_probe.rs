//! Live check of the Yahoo Finance and ECB integration, outside the app:
//!
//!     cargo run --example yahoo_probe -- IE00B4L5Y983 DK0062498333 US67066G1040
//!     cargo run --example yahoo_probe -- LU1781541179=LCUW.DE   # a symbol set by hand
//!     cargo run --example yahoo_probe -- "?Amundi MSCI World"   # what Yahoo's search lists
//!
//! For each ISIN: the symbol picked, and the DKK price per unit at each year end
//! since 2021 plus today, converted at the ECB reference rate of that day. Sends
//! only the ISINs, the resulting symbols, currency codes and dates.
// Spec: keel.TYP-5
#![forbid(unsafe_code)]


use std::collections::{BTreeMap, BTreeSet};

use wallstreet_lib::ledger::{current_year, Ledger, SymbolInfo};
use wallstreet_lib::market::{self, Need};
use wallstreet_lib::yahoo::{civil_date, Client};
use wallstreet_lib::{fx, rates};

fn main() {
    let isins: Vec<String> = std::env::args().skip(1).collect();
    if isins.is_empty() {
        eprintln!("usage: yahoo_probe <ISIN>...");
        std::process::exit(2);
    }
    if let Some(q) = isins.first().and_then(|a| a.strip_prefix('?')) {
        let quotes = tauri::async_runtime::block_on(Client::new().expect("http client").search(q)).expect("search");
        for q in quotes {
            println!("{:<14} {:<5} {:<10} {}", q.symbol, q.exchange, q.quote_type, q.name());
        }
        return;
    }
    let mut known = BTreeMap::new();
    let needs: Vec<Need> = isins
        .iter()
        .map(|arg| {
            let (isin, symbol) = arg.split_once('=').unwrap_or((arg, ""));
            if !symbol.is_empty() {
                known.insert(isin.to_string(), SymbolInfo {
                    symbol: symbol.into(),
                    exchange: String::new(),
                    currency: String::new(),
                    name: String::new(),
                    manual: true,
                });
            }
            Need { isin: isin.to_string(), name: arg.clone(), first_year: 2021 }
        })
        .collect();
    let (fetched, ledger) = tauri::async_runtime::block_on(async {
        let client = Client::new().expect("http client");
        let fetched = market::fetch(&client, &needs, &known, current_year(), market::now()).await;
        let mut ledger = Ledger::default();
        let wanted: BTreeSet<(String, i32)> = fetched.currency_years();
        match rates::fetch(&wanted, &civil_date(market::now(), 0)).await {
            Ok(r) => rates::store(&mut ledger, r, 0),
            Err(e) => eprintln!("ECB: {e}"),
        }
        (fetched, ledger)
    });
    let (prices, failures) = market::price(&fetched, |cur, date| fx::reference_rate(&ledger.fx_reference, cur, date));
    for (isin, info) in &fetched.symbols {
        println!("{isin} → {} ({}, {}) {}", info.symbol, info.exchange, info.currency, info.name);
        for (y, p) in prices.get(isin).into_iter().flatten() {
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
    for f in fetched.failures.iter().chain(&failures) {
        println!("FAILED {} {}: {}", f.isin, f.name, f.reason);
    }
}

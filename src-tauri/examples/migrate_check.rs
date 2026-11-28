//! Check the move from the JSON files into SQLite on real data, without touching it:
//!
//!     cargo run --example migrate_check -- "$HOME/Library/Application Support/dk.madsbuch.wallstreet"
//!
//! Copies `ledger.json` and `settings.json` from that folder into a temporary one,
//! runs the app's migration there, reads the database back and compares it with
//! the JSON. Prints counts, never API keys.
// Spec: keel.TYP-5
#![forbid(unsafe_code)]


use std::path::Path;

use wallstreet_lib::db;
use wallstreet_lib::ledger::Ledger;
use wallstreet_lib::settings::{Provider, Settings};

fn main() {
    let dir = std::env::args().nth(1).expect("usage: migrate_check <app data folder>");
    let src = Path::new(&dir);
    let tmp = std::env::temp_dir().join(format!("wallstreet-migrate-check-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    for f in ["ledger.json", "settings.json"] {
        if src.join(f).exists() {
            std::fs::copy(src.join(f), tmp.join(f)).unwrap();
        }
    }
    let json = Ledger::load_json(&tmp.join("ledger.json")).expect("ledger.json");
    let settings_json: Settings = std::fs::read(tmp.join("settings.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();

    let mut conn = db::open(&tmp.join(db::FILE_NAME)).expect("database");
    let moved = db::migrate_from_json(&mut conn, &tmp).expect("migration");
    let back = db::load(&mut conn).expect("load");
    let settings_back = db::load_settings(&mut conn).expect("settings");

    let same = serde_json::to_value(&back).unwrap() == serde_json::to_value(&json).unwrap();
    let keys_same = [Provider::OpenRouter, Provider::Anthropic]
        .iter()
        .all(|p| settings_back.api_key(*p) == settings_json.api_key(*p));
    println!("moved files: {moved}");
    println!(
        "transactions {}, imports {}, positivliste {}, manual prices {}, market prices {}, symbols {}, fx rates {}",
        back.transactions.len(),
        back.imports.len(),
        back.positivliste.as_ref().map(|p| p.entries.len()).unwrap_or(0),
        back.prices.values().map(|m| m.len()).sum::<usize>(),
        back.market_prices.values().map(|m| m.len()).sum::<usize>(),
        back.symbols.len(),
        back.fx_reference.values().map(|m| m.len()).sum::<usize>(),
    );
    println!(
        "settings: provider {:?}, openrouter key {}, anthropic key {}",
        settings_back.provider,
        if settings_back.api_key(Provider::OpenRouter).is_some() { "present" } else { "none" },
        if settings_back.api_key(Provider::Anthropic).is_some() { "present" } else { "none" },
    );
    println!("ledger identical after the move: {same}");
    println!("settings and keys identical after the move: {keys_same}");
    drop(conn);
    let _ = std::fs::remove_dir_all(&tmp);
    if !(same && keys_same) {
        std::process::exit(1);
    }
}

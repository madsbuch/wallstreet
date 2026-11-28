//! Live check of reading a statement, outside the app, with the app's own settings
//! (service, key and model as set on its Settings page):
//!
//!     cargo run --example read_statement -- <statement.pdf> "$HOME/Library/Application Support/dk.madsbuch.wallstreet"
//!
//! The second argument is the app's data folder, holding `wallstreet.sqlite`.
//! Prints what the model read and the year-end prices the app would propose.
//! Read-only: the database is read through a temporary copy. The statement is sent
//! to the service chosen in the settings.
// Spec: keel.TYP-5
#![forbid(unsafe_code)]


use std::path::Path;

use wallstreet_lib::{db, reader, statements};

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(file), Some(dir)) = (args.next(), args.next()) else {
        eprintln!("usage: read_statement <statement> <app data folder>");
        std::process::exit(2);
    };
    let (ledger, settings) = db::load_copy(&Path::new(&dir).join(db::FILE_NAME)).expect("readable database");
    let bytes = std::fs::read(&file).expect("readable statement");
    let name = Path::new(&file).file_name().unwrap().to_string_lossy().to_string();
    eprintln!("Reading with {} ({})…", settings.provider.label(), settings.model());
    let reading = tauri::async_runtime::block_on(reader::read(&settings, &name, &bytes)).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1)
    });
    println!("{}", serde_json::to_string_pretty(&reading).unwrap());
    let result = statements::propose(&ledger, &name, reading);
    println!("\nyear: {:?}  problem: {:?}", result.year, result.problem);
    for p in result.proposals {
        println!(
            "[{}] {:<45} {:?} price={:?} øre  {}",
            if p.selected { "x" } else { " " },
            p.ledger_name.unwrap_or(p.name),
            p.matched_by,
            p.price,
            p.problem.unwrap_or(p.basis)
        );
    }
}

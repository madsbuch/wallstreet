//! Differential test: the Rust model must agree exactly with the Lean model.
//!
//! Builds random portfolio scenarios (several instruments, trades, dividends,
//! splits, exchanges between instruments, missing prices), runs each one through the
//! compiled Lean executable (`lean/.lake/build/bin/wallstreet-model`, built with
//! `bun run lean:build`) and through `wallstreet_lib::model`, and compares the outputs
//! line by line.
//!
//! If the Lean binary is missing, the test is skipped with a notice, unless
//! `WALLSTREET_REQUIRE_LEAN=1` is set (as in `bun run test`), in which case it fails.
// Spec: keel.TYP-5
#![forbid(unsafe_code)]


use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use wallstreet_lib::model::{analyse_portfolio, PEvent, Regime, Trade, YearResult};

/// xorshift64*: deterministic, dependency-free randomness.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545F4914F6CDD1D)
    }
    fn range(&mut self, lo: i128, hi: i128) -> i128 {
        lo + (self.next() % (hi - lo + 1) as u64) as i128
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.next() % 100 < pct
    }
}

struct Scenario {
    from: i32,
    to: i32,
    instruments: Vec<(String, Regime)>,
    events: Vec<PEvent>,
    prices: HashMap<String, Vec<(i32, i128)>>,
}

fn random_scenario(rng: &mut Rng) -> Scenario {
    let n = rng.range(1, 3) as usize;
    let isins: Vec<String> = (0..n).map(|k| format!("IS{k}")).collect();
    let instruments = isins
        .iter()
        .map(|i| (i.clone(), if rng.chance(50) { Regime::Lager } else { Regime::Realisation }))
        .collect();
    let from = 2015 + rng.range(0, 5) as i32;
    let to = from + rng.range(0, 5) as i32;
    let mut held: HashMap<String, i128> = HashMap::new();
    let mut events = Vec::new();
    for y in from..=to {
        for _ in 0..rng.range(0, 5) {
            let isin = isins[rng.range(0, n as i128 - 1) as usize].clone();
            let h = *held.get(&isin).unwrap_or(&0);
            let roll = rng.range(0, 99);
            let trade = if h <= 0 || roll < 40 {
                let q = rng.range(1, 50_000_000);
                held.insert(isin.clone(), h + q);
                Some(Trade::Buy { qty: q, amount: rng.range(1, 50_000_000) })
            } else if roll < 70 {
                // Mostly partial sales, sometimes the whole position, rarely an oversell.
                let q = match rng.range(0, 9) {
                    0 => h,
                    1 => h + rng.range(1, 1_000_000),
                    _ => rng.range(1, h.max(1)),
                };
                held.insert(isin.clone(), h - q);
                Some(Trade::Sell { qty: q, amount: rng.range(0, 50_000_000) })
            } else if roll < 80 {
                Some(Trade::Dividend { amount: rng.range(-10_000, 1_000_000) })
            } else if roll < 88 {
                let q = rng.range(-h / 2, h);
                held.insert(isin.clone(), h + q);
                Some(Trade::Adjust { qty: q })
            } else {
                None
            };
            match trade {
                Some(t) => events.push(PEvent::Trade { isin, year: y, trade: t }),
                None => {
                    // Exchange part of this position into 0..=2 instruments.
                    let q = rng.range(1, h.max(1));
                    held.insert(isin.clone(), h - q);
                    let ins: Vec<(String, i128)> = (0..rng.range(0, 2))
                        .map(|_| {
                            let i = isins[rng.range(0, n as i128 - 1) as usize].clone();
                            let iq = rng.range(1, 30_000_000);
                            *held.entry(i.clone()).or_default() += iq;
                            (i, iq)
                        })
                        .collect();
                    events.push(PEvent::Exchange { year: y, outs: vec![(isin, q)], ins });
                }
            }
        }
    }
    let mut prices: HashMap<String, Vec<(i32, i128)>> = HashMap::new();
    for i in &isins {
        for y in from..=to {
            if rng.chance(85) {
                prices.entry(i.clone()).or_default().push((y, rng.range(1, 2_000_000)));
            }
        }
    }
    Scenario { from, to, instruments, events, prices }
}

fn to_lean_input(s: &Scenario) -> String {
    let mut out = format!("years {} {}\n", s.from, s.to);
    for (i, r) in &s.instruments {
        let r = match r {
            Regime::Realisation => "realisation",
            Regime::Lager => "lager",
        };
        out += &format!("instrument {i} {r}\n");
    }
    for e in &s.events {
        match e {
            PEvent::Trade { isin, year, trade } => {
                out += &match trade {
                    Trade::Buy { qty, amount } => format!("trade {isin} {year} buy {qty} {amount}\n"),
                    Trade::Sell { qty, amount } => format!("trade {isin} {year} sell {qty} {amount}\n"),
                    Trade::Dividend { amount } => format!("trade {isin} {year} div {amount}\n"),
                    Trade::Adjust { qty } => format!("trade {isin} {year} adjust {qty}\n"),
                }
            }
            PEvent::Exchange { year, outs, ins } => {
                let legs = |ls: &Vec<(String, i128)>| ls.iter().map(|(i, q)| format!(" {i} {q}")).collect::<String>();
                out += &format!("exchange {year} out{} in{}\n", legs(outs), legs(ins));
            }
        }
    }
    for (i, ps) in &s.prices {
        for (y, p) in ps {
            out += &format!("price {i} {y} {p}\n");
        }
    }
    out
}

fn show_opt(v: Option<i128>) -> String {
    v.map(|x| x.to_string()).unwrap_or_else(|| "-".into())
}

/// Must match `showResult` in `lean/Main.lean`.
fn show(isin: &str, r: &YearResult) -> String {
    format!(
        "{isin} {} qty={} cost={} purchases={} proceeds={} realised={} dividends={} vstart={} vend={} lager={} unrealised={}",
        r.year,
        r.pool.qty,
        r.pool.cost,
        r.purchases,
        r.proceeds,
        r.realised,
        r.dividends,
        show_opt(r.value_start),
        show_opt(r.value_end),
        show_opt(r.lager),
        show_opt(r.unrealised_end)
    )
}

fn run_lean(bin: &PathBuf, input: &str) -> String {
    let mut child = Command::new(bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to start Lean model");
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "Lean model failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// Random portfolios per run, unless `WALLSTREET_CONFORMANCE_CASES` says otherwise
/// (spec value `conformance.cases`).
const DEFAULT_CASES: u64 = 300;

// Spec: ENG-3, ENG-4
#[test]
fn rust_model_matches_lean_model() {
    let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../lean/.lake/build/bin/wallstreet-model");
    if !bin.exists() {
        if std::env::var("WALLSTREET_REQUIRE_LEAN").as_deref() == Ok("1") {
            panic!("Lean model not built at {}. Run `bun run lean:build`.", bin.display());
        }
        eprintln!("SKIPPED: Lean model not built at {}. Run `bun run lean:build`.", bin.display());
        return;
    }

    let cases: u64 = std::env::var("WALLSTREET_CONFORMANCE_CASES").ok().and_then(|s| s.parse().ok()).unwrap_or(DEFAULT_CASES);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for case in 0..cases {
        let s = random_scenario(&mut rng);
        let input = to_lean_input(&s);
        let lean = run_lean(&bin, &input);
        let years: Vec<i32> = (s.from..=s.to).collect();
        let rust: String = analyse_portfolio(&s.events, &s.instruments, &s.prices, &years)
            .iter()
            .flat_map(|(isin, rs)| rs.iter().map(move |r| show(isin, r) + "\n"))
            .collect();
        assert_eq!(rust, lean, "case {case} diverged.\n--- input ---\n{input}");
    }
}

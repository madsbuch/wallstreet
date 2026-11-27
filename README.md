# Wallstreet

<img src="design/logo.svg" width="96" align="right" alt="Wallstreet logo">

A private, offline app that reads your **Nordnet** ledger and answers one question
per account:

> Of my return, how much falls under **lagerbeskatning**, how much under
> **realisationsbeskatning** (realised now vs. deferred until sold), and how much is
> dividends?

It categorises return by tax regime. It does **not** compute tax.

Built with Tauri 2 (Rust backend, React + TypeScript frontend). The financial model
is specified and proven in **Lean 4**. Targets: macOS on Apple silicon (DMG) and
Android.

## What it does

- **Ingests Nordnet CSV exports** (*Transaktioner og notaer → Eksportér*). It handles
  Nordnet's UTF-16/tab format, Danish decimal commas and the duplicate `Valuta`
  columns. Re-importing overlapping exports is idempotent: rows are keyed by depot +
  Nordnet transaction ID, and cancelled rows (`Makuleringsdato`) are excluded.
- **Ingests SKAT's positivliste** (Excel; aktiebaserede investeringsselskaber). The
  ISIN column is found by header, and every ISIN is checksum-validated.
- **Classifies each instrument**:
  - on the positivliste → lager, aktieindkomst (ABL § 19 B)
  - otherwise → realisation, aktieindkomst (shares, distributing funds; average
    cost per ABL § 26)
  - you can override either way, including lager, kapitalindkomst for investment
    companies not on the list.
- **Accounts.** Each Nordnet depot is given a type: *Frit depot*, *Aktiesparekonto*,
  *Ratepension*, *Livrente*, *Aldersopsparing* (or *Excluded*), plus an optional
  name.
  - All frit depots form **one** account and share one average-cost pool per ISIN,
    because gennemsnitsmetoden applies across all your ordinary depots. Instruments
    are lager or realisation by classification.
  - An aktiesparekonto and each pension account are separate accounts where
    *everything* is lager (ASK rules / PAL).
- **Splits each year's return** into lager (aktie / kapital), realised gains, the
  change in unrealised (deferred) gains, and dividends (gross, with withholding tax
  shown). You enter year-end prices per holding; the current year uses today's
  price.
- **Corporate actions from the ledger alone.** Splits, exchanges and mergers
  (`Bytte`), emissions, rights and transfers in and out are read from the export.
  Units come from `Totalt antal`, otherwise from the label or sign. Cost basis moves
  with exchanged units, splits keep cost, and paid emissions are buys. Transfers in
  take their cost from `Indkøbsværdi`, or from a cost you enter when the export has
  none. Transfers between your own frit depots cancel out.
- **Market prices from Yahoo Finance.** "Update prices" on Holdings looks up each
  ISIN and picks the listing Nordnet trades: Copenhagen for DK, NYSE/Nasdaq for
  US, Xetra first for UCITS ETFs. You can override the symbol per holding. It then
  stores:
  - the last close on or before 31 December for every year held, un-adjusted for
    later splits (Yahoo's history is split-adjusted) and converted to DKK at the
    same day's `XXXDKK=X` close;
  - the latest price for the current year.

  A price you type in always wins. Try it from the terminal with
  `cargo run --example yahoo_probe -- <ISIN>…` in `src-tauri/`.
- **Foreign-currency settlement.** Converted with rates implied by the ledger's own
  currency-exchange rows (closest exchange to the date), or a manual per-year rate.

## How Lean is used

`lean/` holds the source of truth for all the maths:

- `Wallstreet/Model.lean`: the average-cost pool, trades (buy, sell, dividend,
  unit adjustment), the lager gain, the per-year analysis, and the portfolio level:
  corporate-action exchanges that move cost basis between instruments (`resolve`,
  `alloc`). Exact integer arithmetic: øre and micro-units, Euclidean division.
- `Wallstreet/Theorems.lean`: machine-checked properties, including:
  - `sell_conserves_cost`, `costOf_bounds`: average cost never invents or loses
    basis
  - `realised_identity`: realised = proceeds − purchases + Δ cost basis
  - `realisation_growth_split`: growth = realised + Δ unrealised
  - `lager_is_growth`, `lager_telescopes`: lager taxes exactly the growth, nothing
    twice
  - `sell_at_cost_realises_nothing`, `alloc_sum`: an exchange realises no gain, and
    distributes exactly the cost taken out, to the øre
- `Main.lean`: the `wallstreet-model` executable, used as a test oracle.

The Rust backend (`src-tauri/src/model.rs`) is a line-by-line port. It has to run
natively on Android, where the Lean runtime isn't practical.
`src-tauri/tests/lean_conformance.rs` runs hundreds of random scenarios through both
the Lean executable and the Rust port and requires byte-identical results. **Change
the Lean model first**, then the port, then run `bun run test`.

## Layout

```
lean/                  Lean 4 model, proofs, oracle executable
src-tauri/src/
  model.rs             port of the Lean model
  nordnet.rs           Nordnet CSV parser
  accounts.rs          depots → accounts (frit pooled; ASK/pension per depot)
  events.rs            ledger rows → model events (trades, dividends, corporate actions)
  fx.rs                foreign-currency conversion from the ledger's own FX rows
  positivliste.rs      SKAT Excel reader (calamine)
  ledger.rs            persisted state (JSON in the app data dir)
  analysis.rs          ledger → model → per-year report
  lib.rs               Tauri commands
src-tauri/tests/       Lean conformance test + synthetic Nordnet fixture
src-tauri/examples/    demo_report: headless end-to-end run on the fixture
src/                   React UI (Overview, Holdings, Ledger, Data)
design/                logo master + brand guide
```

## Development

Requirements: Rust (with `aarch64-linux-android` for Android), Bun, Lean via
`elan`, and Android Studio with SDK and NDK for Android.

```sh
bun install
bun run app              # desktop dev window (tauri dev)
bun run test             # build Lean model + proofs, run all Rust tests incl. conformance
bun run typecheck
```

### Development vs. production data

Dev and production never share data, so you can run the installed app and develop
on the same machine:

| | Production (DMG) | Development (`bun run app`) |
| --- | --- | --- |
| Identifier | `dk.madsbuch.wallstreet` | `dk.madsbuch.wallstreet.dev` (`src-tauri/tauri.dev.conf.json`) |
| Ledger | `~/Library/Application Support/dk.madsbuch.wallstreet/ledger.json` | `~/Library/Application Support/dk.madsbuch.wallstreet.dev/dev/ledger.json` |
| Browser storage key | `wallstreet.depots` | `wallstreet.dev.depots` |
| UI | — | red **DEV** badge, window title "Wallstreet (dev)" |

As a second safeguard, every debug build writes to a `dev/` sub-directory, so a
debug build started without the dev config (plain `bun run tauri dev`, or
`android dev`) still can't open the production ledger. Debug builds also honour
`WALLSTREET_DATA_DIR=/some/tmp/dir` for throwaway test data; release builds ignore
it. The demo fixture (`cargo run --example demo_report`) only prints JSON and never
writes to any app directory.

### macOS (Apple silicon) DMG

```sh
bun run build:mac
# → src-tauri/target/aarch64-apple-darwin/release/bundle/dmg/Wallstreet_0.1.0_aarch64.dmg
```

The DMG is unsigned. To distribute it, set `APPLE_SIGNING_IDENTITY` (and notarisation
credentials) as described in Tauri's macOS signing guide.

### Android

```sh
export ANDROID_HOME=$HOME/Library/Android/sdk
export NDK_HOME=$ANDROID_HOME/ndk/<version>
bun run android:dev      # run on a device or emulator
bun run build:android    # release APK + AAB (aarch64)
```

The Android project (`src-tauri/gen/android`) is generated, not committed. After
`bun run android:init`, run `bun scripts/android-signing.mjs` to make release
builds sign with `src-tauri/gen/android/keystore.properties` (git-ignored):

```properties
keyAlias=wallstreet
password=<password from ../signing-keys/wallstreet/signing.json>
storeFile=/absolute/path/to/signing-keys/wallstreet/wallstreet-release.jks
```

Debug builds install as `dk.madsbuch.wallstreet.dev`, next to the release app.

## CI

GitHub Actions, following madsbuch/commonplace:

| Workflow | When | What |
| --- | --- | --- |
| `check.yml` | every push | typecheck + bundle the frontend, build the Lean model and proofs, `bun run test` (incl. the Lean ↔ Rust conformance test) |
| `macos.yml` | push to `main` | Apple-silicon DMG, signed ad hoc → artifact + the rolling `latest` release |
| `android-apk.yml` | push to `main` | generates the Android project, signs with the release key → APK artifact + `latest` release |

Android signing uses the `ANDROID_KEYSTORE` (base64 keystore),
`ANDROID_KEYSTORE_PASSWORD` and `ANDROID_KEY_ALIAS` secrets. The key is backed up in
`../signing-keys/wallstreet/`. **Never regenerate it**: Android only installs
updates signed with the same key. The macOS app is not notarised. Gatekeeper asks
you to allow it on first launch (right-click → Open).

## Data and privacy

Everything stays on the device: `ledger.json` in the app data directory (shown on
the Data screen). The only network traffic is "Update prices": the Rust backend
sends ISINs and ticker symbols to Yahoo Finance, never quantities, amounts or
account data. The webview itself can't make network calls; its CSP blocks them.

## Scope and limits

- No tax calculation (rates, progression thresholds, loss carry-forwards, spouse
  rules). The app shows which regime each krone falls under.
- Corporate actions are grouped per trade date. An exchange into several
  instruments splits cost by units, not by market value. A cash component in an
  exchange is ignored. Rows that move units out of an account on a different day
  than they arrive elsewhere are treated as out at cost and in with unknown cost.
  All of these are flagged on the holding.
- Nordnet's labels for corporate actions vary. Wallstreet recognises those in
  Nordnet's glossary ("Split overf. VP", "Bytte indlæg VP", "Emission indlæg VP",
  "Tild. Indlæg retter", "Indlæg/Udtag VP" …). Unrecognised rows that move units of
  an ISIN are still handled from `Totalt antal`.
- Yahoo Finance is an unofficial source. ISIN search can miss newer funds; set the
  symbol by hand when it does. Year-end values may differ slightly from what Nordnet
  reports to SKAT.

This app gives insight, not tax advice.

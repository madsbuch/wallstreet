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
  US, Xetra first for UCITS ETFs. When Yahoo's ISIN search finds nothing, or only
  a listing on a worse exchange, OpenFIGI's tickers for the ISIN are tried on
  Yahoo in the same order. Year-ends Yahoo has no close for (older prices of Danish
  investment funds, for example) come from Nasdaq Nordic's official prices. You can
  override the symbol per holding. It then
  stores:
  - the last close on or before 31 December for every year held, un-adjusted for
    later splits (Yahoo's history is split-adjusted) and converted to DKK at the
    same day's `XXXDKK=X` close;
  - the latest price for the current year.

  A price you type in always wins. Try it from the terminal with
  `cargo run --example yahoo_probe -- <ISIN>…` in `src-tauri/`.
- **Statements read by a language model.** Drop annual or depot statements (PDF,
  images, text) on the Data screen. The model reads each holding's value at the
  statement's date with a JSON-schema structured output. The app then checks the
  date is a year end, matches by ISIN (or name, marked), converts to DKK at the ECB
  rate of that date and compares units with the ledger. It proposes year-end prices
  for you to confirm. Registered prices are manual prices that say which statement
  they came from.
  - **Settings → Statements:** *Read with* picks **OpenRouter** (default, model
    `anthropic/claude-opus-5.5`) or **Anthropic's API** directly (model
    `claude-opus-5-5`), with a model override. The OpenRouter key is the
    analyst's (Settings → Analyst); the Anthropic key is set here. The settings
    are the only place these are set: no environment variables.
  - **Keys** are kept on the device in the app's database (mode 600), checked
    with their service when saved, and shown only by their last four characters.
  - **Try it read-only** with the app's own settings, from `src-tauri/`:
    `cargo run --example read_statement -- <file> "$HOME/Library/Application Support/dk.madsbuch.wallstreet"`.
- **The analyst.** A chat beside the open screen (over it on a phone), opened
  from the header. It runs on the OpenRouter model you pick under Settings →
  Analyst, with your own key, and nothing is sent until you send a message. It
  reads the ledger with SQL on a read-only connection that can't see the settings
  or the chats, and reads each account's computed report. It can set prices,
  classifications, symbols, depot types, rates and transfer costs when you ask,
  each with an undo; overwriting or removing a value waits for your confirmation.
  Chats are kept in the database, titled by the model, and can be renamed or
  deleted.
- **Settings** (gear at the far end of the header, ⌘, on macOS) have two
  sections, Statements and Analyst, each at its own address
  (`/settings/statements`), so a message saying something isn't set up links
  straight to it. Changes apply as they are made; keys are saved explicitly
  and checked.
- **Foreign-currency settlement.** Amounts settled in EUR, USD and other currencies
  are converted at the **ECB euro reference rate of the trade date** (the closest
  earlier business day on weekends and holidays). The app fetches these rates by
  itself: on import, on price updates, and when an account has amounts it can't
  convert. They are kept on the device, and a year that's over is fetched once.
  Rates implied by the ledger's own currency exchanges are the fallback, and a
  manual per-year rate overrides both. Market prices are converted with the same
  ECB rates.

## Spec

What Wallstreet is meant to do is written in [`.spec/`](.spec), in the format of
[madsbuch/better-github](https://github.com/madsbuch/better-github)
([format for agents](https://github.com/madsbuch/better-github/blob/main/spec-llms.txt)).
Every `.json` file is a part of the product. Its requirements have stable ids
(`REA-1`), versions with history, and deprecations instead of deletions. Better
GitHub shows it as an outline, compares versions and reviews spec changes in pull
requests.

- The code cites the spec, never the other way round: `// Spec: REA-1` (in
  Lean `-- Spec:`) sits above the code that meets a requirement and the test
  that proves it.
- `tests/spec.test.ts` fails when the spec doesn't fit the schema, an id is
  used twice, a reference or figure leads nowhere, a version lacks its history,
  or the code cites an id that doesn't exist or is deprecated.
- `tests/values.test.ts` fails when a constant in the code drifts from the
  spec's named value: colours, account types, the quantity scale, the
  conformance case count, the retry policy, the development suffix.
- Both run with `bun test`, as part of `bun run test` and CI.
- **Shared parts** from
  [madsbuch/spec-repo](https://github.com/madsbuch/spec-repo) are imported as
  byte-identical copies at a recorded commit and tree, and cited by their own ids:
  - **Keel** (`.spec/keel/`): type safety, the JSON boundary, the build and the
    package age, enforced by `eslint.config.js`, `src/lib/schemas.ts`,
    `bunfig.toml` and `#![deny(unsafe_code)]`.
  - **Dial** (`.spec/dial/`): the settings: one entry, sections with addresses,
    changes that apply at once.
  - **Counsel** (`.spec/counsel/`): the analyst. Wallstreet's side of it is
    `.spec/analyst.json` (`ANL-`).

  Update one with `bun ../spec-repo/scripts/import.mjs <part>` from this
  repository, with spec-repo checked out beside it.

## Persistence

Everything, settings and API keys included, is stored in one SQLite database,
`wallstreet.sqlite`, through the Diesel ORM. SQLite is compiled into the app
(`libsqlite3-sys` with `bundled`), so macOS and Android use the same version.

- **Schema:** `src-tauri/migrations/` defines the schema. The migrations are
  embedded in the app and run when the database opens, and `src/schema.rs` holds
  Diesel's table definitions. A round-trip test fails if the two disagree. To
  change the schema, add a new migration; never edit one that has shipped.
- **Changes:** the app works on the ledger in memory. A change is made on a copy,
  and the tables it touched are written in one transaction. Only then does the copy
  replace the ledger, so memory and disk never disagree.
- **Upgrading from the JSON files:** on first start, an existing `ledger.json` and
  `settings.json` are moved into the database in one transaction. They're then
  renamed to `*.json.migrated` as a backup. To check the move on real data first,
  without touching it, run from `src-tauri/`:
  `cargo run --example migrate_check -- "$HOME/Library/Application Support/dk.madsbuch.wallstreet"`.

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
  ledger.rs            the app's data, worked on in memory
  db.rs, schema.rs     SQLite persistence through Diesel; migrations/ is the schema
  analysis.rs          ledger → model → per-year report
  actions.rs           every change to the ledger, shared by the commands and the analyst, with undo
  analyst.rs           the analyst: OpenRouter streaming, tools, instructions
  sqlread.rs           the analyst's read-only SQL connection (hidden tables, row cap, timeout)
  chats.rs             chats kept in the database
  menu.rs              the macOS menu (Settings… ⌘,)
  lib.rs               Tauri commands
src/
  pages/               one file per address (generouted); src/router.ts is generated from them
  screens/             the screens the pages show
  components/Analyst.tsx  the analyst's chat panel
  lib/schemas.ts       zod schemas for every command's answer (Keel's JSON boundary)
src-tauri/tests/       Lean conformance test + synthetic Nordnet fixture
src-tauri/examples/    demo_report: headless end-to-end run on the fixture
src/                   React UI (Overview, Holdings, Ledger, Data, Settings)
design/                logo master + brand guide
```

## Development

Requirements: Rust (with `aarch64-linux-android` for Android), Bun, Lean via
`elan`, and Android Studio with SDK and NDK for Android.

```sh
bun install
bun run app              # desktop dev window (tauri dev)
bun run test             # spec checks, Lean model + proofs, all Rust tests incl. conformance
bun run typecheck
bun run lint             # the Keel rules: no casts, no `any`, JSON only through src/lib/schemas.ts
bun run build            # typecheck + lint + bundle (what CI runs)
```

### Development vs. production data

Dev and production never share data, so you can run the installed app and develop
on the same machine:

| | Production (DMG) | Development (`bun run app`) |
| --- | --- | --- |
| Identifier | `dk.madsbuch.wallstreet` | `dk.madsbuch.wallstreet.dev` (`src-tauri/tauri.dev.conf.json`) |
| Database | `~/Library/Application Support/dk.madsbuch.wallstreet/wallstreet.sqlite` | `~/Library/Application Support/dk.madsbuch.wallstreet.dev/dev/wallstreet.sqlite` |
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
| `check.yml` | every push | typecheck + bundle the frontend, build the Lean model and proofs, `bun run test` (spec checks and the Lean ↔ Rust conformance test included) |
| `macos.yml` | push to `main` | Apple-silicon DMG, signed ad hoc → artifact + the rolling `latest` release |
| `android-apk.yml` | push to `main` | generates the Android project, signs with the release key → APK artifact + `latest` release |

Android signing uses the `ANDROID_KEYSTORE` (base64 keystore),
`ANDROID_KEYSTORE_PASSWORD` and `ANDROID_KEY_ALIAS` secrets. The key is backed up in
`../signing-keys/wallstreet/`. **Never regenerate it**: Android only installs
updates signed with the same key. The macOS app is not notarised. Gatekeeper asks
you to allow it on first launch (right-click → Open).

## Data and privacy

Everything stays on the device in one SQLite database, `wallstreet.sqlite`, in the
app data directory (shown on
the Data screen). The only network traffic is market data: "Update prices" sends
ISINs and ticker symbols to Yahoo Finance (and ISINs Yahoo can't find to
OpenFIGI, Bloomberg's open ISIN-to-ticker mapping, and to Nasdaq Nordic), and fetching exchange rates sends
currency codes and dates to the ECB. Quantities, amounts and account data are
never sent there. The one exception is a statement you drop on the Data screen:
that file is sent to the service chosen on the Settings page (OpenRouter by
default, or Anthropic's API) to be read, with your own API key. The webview itself can't make network calls; its CSP blocks them.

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

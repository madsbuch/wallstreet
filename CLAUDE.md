# Wallstreet

A Tauri 2 app (React + TypeScript frontend in `src/`, Rust backend in
`src-tauri/`) for macOS (Apple silicon) and Android. It reads Nordnet
transaction exports and shows which Danish tax regime each krone of return
falls under. The financial model is written and proven in Lean (`lean/`); the
Rust backend runs a port of it. JavaScript tooling is Bun, never npm or pnpm.

## The spec

What the product is meant to do is written in `.spec/`, in the format of
https://github.com/madsbuch/better-github/blob/main/spec-llms.txt (read it
before editing the spec).

- The spec comes first: a change to what the product does starts as a new
  requirement, a new `version` of one (old text into `history`, with the
  `reason`), or a deprecation with its reason. Nothing is deleted,
  renumbered or reused; history is never edited.
- Before adding a requirement, look among the deprecated ones for the same
  idea; don't bring one back without asking.
- What isn't decided stays out of the spec. Ask instead of guessing.
- Requirement id prefixes: `APP-` (the product), `LED-` (ledger), `NOR-`
  (Nordnet export), `POS-` (positivliste), `CA-` (corporate actions), `FX-`
  (foreign currency), `ACC-` (accounts), `MOD-` (tax model), `REA-`
  (realisation), `LAG-` (lager), `RET-` (return), `PRC-` (market prices),
  `UI-` (screens), `OVR-` (overview), `HLD-` (holdings), `LDG-` (ledger view),
  `DAT-` (data), `BRD-` (identity), `ENG-` (engineering), `DEV-` (development
  builds), `STM-` (statements read by a language model via OpenRouter or Anthropic),
  `ANL-` (the analyst, Wallstreet's use of Counsel), `SNC-` (sync, Wallstreet's use of
  Tandem), `DGN-` (diagnostics). Stories use `US-`. Requirements keep their id when moved.
- The spec never names code; code names the spec. Code or a test that exists
  to meet a requirement carries `// Spec: REA-1` (ids only) on its own line, in
  the language's comment syntax (`-- Spec:` in Lean, `# Spec:` in YAML,
  `/* Spec: */` in CSS). When a requirement changes, search for its id. Code
  cites only requirements that hold: not deprecated ones.
- Constants in the code follow the spec's named values; change both together.
  `tests/values.test.ts` holds them to the spec: theme colours, account types,
  the quantity scale (Rust and Lean), the conformance case count, Yahoo's retry
  policy, the development identifier suffix, Tandem's pairing-code lifetime
  and snapshot ages, and how many diagnostics entries are kept.
- `tests/spec.test.ts` (part of `bun test`, and of `bun run test`) checks the
  spec: schema, unique ids, references, named values, histories, imported
  shared parts, and that every `Spec:` citation names a requirement that holds.
- Four shared parts are imported from madsbuch/spec-repo, each in its own
  folder (`.spec/keel`, `.spec/dial`, `.spec/counsel`, `.spec/tandem`) and recorded under
  `imports` in `.spec/index.json`. The copies are byte-identical: never edit
  them. To update one, check spec-repo out beside this repository at the commit
  wanted and run `bun ../spec-repo/scripts/import.mjs <part>` (it also prints
  the part's groundwork). Cite their ids as `keel.ENG-2`, `dial.SEC-9`,
  `counsel.ACT-6`, `tandem.SYN-5`. Wallstreet's own values for a part go in the import's
  `values` (Counsel's profession is "analyst").
- Keel, type safety and the JSON boundary:
  - No `as` casts (only `as const`), no `!`, no `any`, no `@ts-*` comments;
    `eslint-disable` only for `react-hooks/exhaustive-deps`. The Rust app crate
    denies `unsafe`; the examples and tests forbid it.
  - `JSON.parse` only in `src/lib/schemas.ts` (`parseJson`); every Tauri
    command's answer is parsed by its zod schema there, and the frontend's
    types are inferred from those schemas. Never `invoke<T>`. Parsing is
    strict: what doesn't fit fails, fields a schema doesn't name are dropped,
    and forgiveness (as for a model's answer in `reader.rs`) comes only from
    optional fields, never from coercion.
  - `bun run build` typechecks, lints (`eslint.config.js`) and bundles;
    packages install only 14 days after release (`bunfig.toml`).
- Dial, the settings: places have addresses (generouted, typed routes: each
  file in `src/pages/` is a route, and `src/router.ts` is generated from them,
  so link with its `Link`/`useNavigate`). The settings are `/settings/<section>`
  with the sections in `src/screens/Settings.tsx` (`SECTIONS`); a new section
  is a new file in `src/pages/settings/` and a new `UI-8` version.
- Counsel, the analyst: its actions are the same functions the commands call,
  so a change from the analyst gets the same checks; a new command that changes
  data needs an analyst action too (`counsel.ACT-3`), and one that overwrites or
  removes data is a proposal the user confirms (`ANL-4`). Its SQL runs on a
  second, read-only connection that can't see the hidden tables (`ANL-5`).

## The financial model

- Lean first. A change to the maths is made in `lean/Wallstreet/Model.lean`
  (with its proofs in `Theorems.lean` still checking), then ported line by line
  to `src-tauri/src/model.rs`. `src-tauri/tests/lean_conformance.rs` runs random
  portfolios through both and fails on any difference.
- Money is øre and quantities are millionths of a unit, as integers; division
  is Euclidean (`div_euclid` in Rust). No floating point in the model.

## Persistence

- Everything (ledger, settings, API keys) is in one SQLite database through Diesel
  (`src-tauri/src/db.rs`, `schema.rs`, `migrations/`). No JSON files, no env vars.
  Beside the database are only sync's marker and the diagnostics log
  (`diagnostics.rs`, `DGN-3`): note what goes wrong with `diagnostics::note`.
- A schema change is a new migration in `src-tauri/migrations/` plus the matching
  `schema.rs` change; never edit a migration that has shipped. The round-trip test
  in `db.rs` must keep passing.
- Commands change data through `AppState::update(&[Table::…], …)`, naming every
  table they touch; settings through `update_settings`. The ledger changes the
  screens and the analyst make are `Action`s (`actions.rs`), each knowing what it
  overwrites and how to undo itself.
- The analyst's chats (`chats`, `chat_messages`, `chat_items`,
  `analyst_changes`) aren't part of the ledger: `chats.rs` writes them directly,
  row by row, as an answer streams. They are hidden from the analyst's SQL, as are
  the settings (`sqlread.rs`).

## Checks

- `bun run test`: spec checks, Lean build (every proof), Rust tests including
  the conformance test.
- `bun run typecheck` and `bun run build` for the frontend.
- Development builds use their own identifier and data folder (`DEV-1`); never
  point a development build at the production ledger.

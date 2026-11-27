/-!
# Wallstreet tax model — Danish "frit depot"

This file is the **source of truth** for the financial computations in the app.
The Rust backend (`src-tauri/src/model.rs`) is a line-by-line port of the
definitions below, and the test `src-tauri/tests/lean_conformance.rs` checks that
the two agree on randomly generated scenarios by running the compiled
`wallstreet-model` executable (see `Main.lean`).

All arithmetic is exact integer arithmetic so that Lean and Rust agree to the øre:

* `Money` is an amount in **øre** (1/100 DKK).
* `Qty` is a quantity in **micro-units** (1/1 000 000 of a share/unit), which
  covers fractional shares.
* Division is Euclidean (`Int./` in Lean, `i128::div_euclid` in Rust).

## Tax regimes modelled

* `Regime.realisation` — realisationsbeskatning. Gains are taxed when sold.
  The cost basis uses the average-cost method (gennemsnitsmetoden, ABL § 26).
  This covers ordinary listed shares and distributing (udloddende) funds.
* `Regime.lager` — lagerbeskatning (ABL § 19 / § 19 B). Each year's change in
  market value is taxed whether or not it is sold. This covers investment companies
  (investeringsselskaber), for example accumulating ETFs. Instruments on SKAT's
  positive list (ABIS-listen) are taxed as aktieindkomst; the rest as
  kapitalindkomst. That income-type label does not change the gain itself, so
  it lives outside this model.
-/

-- Spec: ENG-2
namespace Wallstreet

/-- An amount of money in øre. (Notation rather than a type alias, so that `omega`
sees plain `Int`.) -/
scoped notation "Money" => Int

/-- A quantity in micro-units. -/
scoped notation "Qty" => Int

/-- Micro-units per whole unit. -/
-- Spec: MOD-1
def qtyScale : Int := 1000000

inductive Regime where
  | realisation
  | lager
  deriving Repr, DecidableEq

/-- A position-changing event on one instrument.

* `buy`/`sell`: `amount` is the total cash in øre *including* fees, as paid for a
  buy or received for a sell. Transfers between instruments (corporate actions) are
  expressed as a `sell` at cost followed by a `buy` at the same cost; see `resolve`.
* `dividend`: cash income (gross, in øre; negative for corrections). It does not
  touch the pool.
* `adjust`: a change in units with no change in cost basis, e.g. a split
  (positive) or reverse split (negative), or units received at zero cost. -/
inductive Trade where
  | buy (qty : Qty) (amount : Money)
  | sell (qty : Qty) (amount : Money)
  | dividend (amount : Money)
  | adjust (qty : Qty)
  deriving Repr

/-! ## Average-cost pool -/

/-- Holding of one instrument under the average-cost method. -/
structure Pool where
  qty : Qty
  cost : Money
  deriving Repr, DecidableEq

namespace Pool

def empty : Pool := ⟨0, 0⟩

/-- Cost basis of `q` units taken out of the pool (gennemsnitsmetoden).
Selling the whole position (or more) releases the entire remaining cost, so no
rounding residue is ever left behind. -/
-- Spec: REA-1, REA-2
def costOf (p : Pool) (q : Qty) : Money :=
  if p.qty ≤ q then p.cost else p.cost * q / p.qty

def buy (p : Pool) (q : Qty) (amount : Money) : Pool :=
  ⟨p.qty + q, p.cost + amount⟩

def sell (p : Pool) (q : Qty) : Pool :=
  ⟨p.qty - q, p.cost - p.costOf q⟩

-- Spec: CA-5
def adjust (p : Pool) (q : Qty) : Pool :=
  ⟨p.qty + q, p.cost⟩

end Pool

/-- Market value of `q` micro-units at `price` øre per whole unit. -/
-- Spec: MOD-4
def marketValue (q : Qty) (price : Money) : Money :=
  q * price / qtyScale

/-! ## Folding a year's trades -/

/-- Running totals while folding over trades. -/
structure Acc where
  pool : Pool
  /-- Realised gain under the average-cost method. -/
  realised : Money
  /-- Total paid for buys. -/
  purchases : Money
  /-- Total received from sells. -/
  proceeds : Money
  /-- Dividends received (gross). -/
  dividends : Money
  deriving Repr, DecidableEq

def Acc.start (p : Pool) : Acc := ⟨p, 0, 0, 0, 0⟩

-- Spec: REA-4
def step (a : Acc) : Trade → Acc
  | .buy q m =>
    { a with pool := a.pool.buy q m, purchases := a.purchases + m }
  | .sell q m =>
    { a with pool := a.pool.sell q,
             proceeds := a.proceeds + m,
             realised := a.realised + (m - a.pool.costOf q) }
  | .dividend m => { a with dividends := a.dividends + m }
  | .adjust q => { a with pool := a.pool.adjust q }

def runTrades (p : Pool) (ts : List Trade) : Acc :=
  ts.foldl step (Acc.start p)

/-- Economic growth over a period: what the position is worth at the end, plus
cash taken out, minus what it was worth at the start, minus cash put in. -/
-- Spec: RET-1
def growth (vStart vEnd : Money) (a : Acc) : Money :=
  vEnd + a.proceeds - vStart - a.purchases

/-- Lager gain for one year. By definition this is the full economic growth of the
year: under lagerbeskatning, all growth is taxed in the year it happens. -/
-- Spec: LAG-1
def lagerGain (vStart vEnd : Money) (a : Acc) : Money :=
  growth vStart vEnd a

/-! ## Multi-year analysis of one instrument -/

structure Instrument where
  regime : Regime
  /-- Trades in chronological order, each tagged with its trade year. -/
  trades : List (Nat × Trade)
  /-- Year-end price (øre per whole unit), keyed by year. -/
  prices : List (Nat × Money)

structure YearResult where
  year : Nat
  /-- Average-cost pool at year end. -/
  pool : Pool
  purchases : Money
  proceeds : Money
  /-- Gain realised (sold) this year under realisationsbeskatning. Zero for lager. -/
  realised : Money
  /-- Dividends received this year (gross). -/
  dividends : Money
  /-- Market value at the start of the year (end of previous year). -/
  valueStart : Option Money
  /-- Market value at year end. `none` if a price is needed but missing. -/
  valueEnd : Option Money
  /-- Taxable lager gain this year. `some 0` for realisation instruments. -/
  lager : Option Money
  /-- Unrealised (untaxed, deferred) gain at year end. `some 0` for lager instruments. -/
  unrealisedEnd : Option Money
  deriving Repr

/-- Value of a holding of `q` at the end of year `y`. An empty holding is worth 0
even without a price. -/
-- Spec: MOD-5
def valueAt (prices : List (Nat × Money)) (y : Nat) (q : Qty) : Option Money :=
  if q = 0 then some 0 else (prices.lookup y).map (marketValue q)

def yearTrades (i : Instrument) (y : Nat) : List Trade :=
  (i.trades.filter (fun t => t.1 == y)).map (·.2)

-- Spec: LAG-2, REA-5, REA-6, MOD-6
def analyseYear (i : Instrument) (y : Nat) (p : Pool) : YearResult :=
  let a := runTrades p (yearTrades i y)
  let vStart := valueAt i.prices (y - 1) p.qty
  let vEnd := valueAt i.prices y a.pool.qty
  let base : YearResult :=
    { year := y, pool := a.pool, purchases := a.purchases, proceeds := a.proceeds,
      realised := 0, dividends := a.dividends, valueStart := vStart, valueEnd := vEnd,
      lager := some 0, unrealisedEnd := some 0 }
  match i.regime with
  | .realisation =>
    { base with realised := a.realised,
                unrealisedEnd := vEnd.map (· - a.pool.cost) }
  | .lager =>
    { base with lager := do
        let s ← vStart
        let e ← vEnd
        pure (lagerGain s e a) }

/-- Analyse an instrument over consecutive, ascending `years`. The first year
should be at or before the first trade. -/
def analyse (i : Instrument) (years : List Nat) : List YearResult :=
  let rec go (p : Pool) : List Nat → List YearResult
    | [] => []
    | y :: ys =>
      let r := analyseYear i y p
      r :: go r.pool ys
  go Pool.empty years

/-! ## Portfolio level: corporate actions and cost-basis transfer

A portfolio is a chronological list of events over several instruments (ISINs).
Most events are plain trades on one instrument. An `exchange` moves units out of
some instruments and into others with no cash. Examples: an exchange of shares in a
merger (A → B), a split recorded as "old units out, new units in", or units leaving
the depots in scope (`ins = []`).

`resolve` turns a portfolio into per-instrument trades:

* every out-leg becomes a `sell` *at its average cost*, so it realises nothing;
* the total cost taken out is split over the in-legs by quantity (`alloc`), and
  each in-leg becomes a `buy` at its share. The last leg takes the rounding
  remainder, so no øre is created or lost (`alloc_sum` in `Theorems.lean`).
-/

inductive PEvent where
  | trade (isin : String) (year : Nat) (t : Trade)
  | exchange (year : Nat) (outs : List (String × Qty)) (ins : List (String × Qty))
  deriving Repr

/-- Average-cost pools per ISIN. -/
abbrev Pools := List (String × Pool)

def Pools.get (ps : Pools) (i : String) : Pool := (ps.lookup i).getD Pool.empty

def Pools.set (ps : Pools) (i : String) (p : Pool) : Pools :=
  (i, p) :: ps.filter (fun e => e.1 != i)

/-- Split cost `c` over legs in proportion to quantity, out of `total` units.
The last leg takes the remainder. -/
-- Spec: CA-4
def alloc : Money → Qty → List (String × Qty) → List (String × Qty × Money)
  | _, _, [] => []
  | c, _, [(i, q)] => [(i, q, c)]
  | c, total, (i, q) :: rest =>
    let share := if total = 0 then 0 else c * q / total
    (i, q, share) :: alloc (c - share) (total - q) rest

structure RState where
  pools : Pools
  /-- Resolved trades, most recent first. -/
  out : List (String × Nat × Trade)

def RState.apply (s : RState) (i : String) (y : Nat) (t : Trade) : RState :=
  { pools := s.pools.set i (step (Acc.start (s.pools.get i)) t).pool,
    out := (i, y, t) :: s.out }

def takeOut (y : Nat) (acc : RState × Money) (o : String × Qty) : RState × Money :=
  let c := (acc.1.pools.get o.1).costOf o.2
  (acc.1.apply o.1 y (.sell o.2 c), acc.2 + c)

def resolveEvent (s : RState) : PEvent → RState
  | .trade i y t => s.apply i y t
  | .exchange y outs ins =>
    let (s1, cost) := outs.foldl (takeOut y) (s, 0)
    let total := (ins.map (·.2)).foldl (· + ·) 0
    (alloc cost total ins).foldl (fun st l => st.apply l.1 y (.buy l.2.1 l.2.2)) s1

-- Spec: CA-3
def resolve (es : List PEvent) : List (String × Nat × Trade) :=
  (es.foldl resolveEvent ⟨[], []⟩).out.reverse

structure Portfolio where
  events : List PEvent
  instruments : List (String × Regime)
  prices : List (String × List (Nat × Money))

def analysePortfolio (p : Portfolio) (years : List Nat) : List (String × List YearResult) :=
  let trades := resolve p.events
  p.instruments.map fun (isin, regime) =>
    let inst : Instrument :=
      { regime,
        trades := (trades.filter (fun t => t.1 == isin)).map (·.2),
        prices := (p.prices.lookup isin).getD [] }
    (isin, analyse inst years)

/-! ## Telescoping lager gains over consecutive years -/

/-- One lager year as (value at year end, proceeds, purchases). -/
abbrev LagerYear := Money × Money × Money

/-- Sum of lager gains over consecutive years, starting from value `s`. -/
def lagerTotal : Money → List LagerYear → Money
  | _, [] => 0
  | s, (e, pr, pu) :: rest => (e + pr - s - pu) + lagerTotal e rest

def lastValue : Money → List LagerYear → Money
  | s, [] => s
  | _, (e, _, _) :: rest => lastValue e rest

end Wallstreet

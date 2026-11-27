import Wallstreet

/-!
# `wallstreet-model`: executable oracle for conformance testing

Reads one portfolio scenario from stdin and prints the per-instrument, per-year
analysis. The Rust test `src-tauri/tests/lean_conformance.rs` generates random
scenarios, runs them through both this executable and the Rust port, and requires
identical output.

Input (one directive per line, integers only, ISINs without spaces):

    years <from> <to>
    instrument <isin> realisation|lager
    trade <isin> <year> buy <qty> <amount>
    trade <isin> <year> sell <qty> <amount>
    trade <isin> <year> div <amount>
    trade <isin> <year> adjust <qty>
    exchange <year> out [<isin> <qty>]* in [<isin> <qty>]*
    price <isin> <year> <price>

Output: one line per instrument and year, instruments in declaration order:

    <isin> <year> qty=… cost=… purchases=… proceeds=… realised=… dividends=… vstart=… vend=… lager=… unrealised=…
-/

open Wallstreet

structure Scenario where
  yFrom : Nat := 0
  yTo : Nat := 0
  instruments : Array (String × Regime) := #[]
  events : Array PEvent := #[]
  prices : Array (String × Nat × Money) := #[]

def int (w : String) : Except String Int :=
  match w.toInt? with
  | some i => pure i
  | none => throw s!"bad integer: {w}"

def nat (w : String) : Except String Nat :=
  match w.toNat? with
  | some n => pure n
  | none => throw s!"bad natural: {w}"

def parseLegs : List String → Except String (List (String × Int))
  | [] => pure []
  | i :: q :: rest => return (i, ← int q) :: (← parseLegs rest)
  | _ => throw "odd number of exchange leg tokens"

def parseLine (s : Scenario) (line : String) : Except String Scenario := do
  let ws := (line.splitOn " ").filter (· ≠ "")
  match ws with
  | [] => pure s
  | ["years", a, b] => pure { s with yFrom := ← nat a, yTo := ← nat b }
  | ["instrument", i, "realisation"] => pure { s with instruments := s.instruments.push (i, .realisation) }
  | ["instrument", i, "lager"] => pure { s with instruments := s.instruments.push (i, .lager) }
  | ["trade", i, y, "buy", q, m] => pure { s with events := s.events.push (.trade i (← nat y) (.buy (← int q) (← int m))) }
  | ["trade", i, y, "sell", q, m] => pure { s with events := s.events.push (.trade i (← nat y) (.sell (← int q) (← int m))) }
  | ["trade", i, y, "div", m] => pure { s with events := s.events.push (.trade i (← nat y) (.dividend (← int m))) }
  | ["trade", i, y, "adjust", q] => pure { s with events := s.events.push (.trade i (← nat y) (.adjust (← int q))) }
  | "exchange" :: y :: "out" :: rest =>
    let outToks := rest.takeWhile (· ≠ "in")
    let inToks := (rest.dropWhile (· ≠ "in")).drop 1
    pure { s with events := s.events.push (.exchange (← nat y) (← parseLegs outToks) (← parseLegs inToks)) }
  | ["price", i, y, p] => pure { s with prices := s.prices.push (i, ← nat y, ← int p) }
  | _ => throw s!"bad line: {line}"

def showOpt : Option Int → String
  | some v => toString v
  | none => "-"

def showResult (isin : String) (r : YearResult) : String :=
  s!"{isin} {r.year} qty={r.pool.qty} cost={r.pool.cost} purchases={r.purchases} " ++
  s!"proceeds={r.proceeds} realised={r.realised} dividends={r.dividends} " ++
  s!"vstart={showOpt r.valueStart} vend={showOpt r.valueEnd} lager={showOpt r.lager} " ++
  s!"unrealised={showOpt r.unrealisedEnd}"

-- Spec: ENG-4
def main : IO UInt32 := do
  let input ← (← IO.getStdin).readToEnd
  match (input.splitOn "\n").foldlM parseLine {} with
  | .error e =>
    IO.eprintln e
    return 1
  | .ok s =>
    let pricesFor (i : String) : List (Nat × Money) :=
      (s.prices.toList.filter (·.1 == i)).map (·.2)
    let p : Portfolio :=
      { events := s.events.toList,
        instruments := s.instruments.toList,
        prices := s.instruments.toList.map fun (i, _) => (i, pricesFor i) }
    let years := (List.range (s.yTo + 1 - s.yFrom)).map (· + s.yFrom)
    for (isin, rs) in analysePortfolio p years do
      for r in rs do
        IO.println (showResult isin r)
    return 0

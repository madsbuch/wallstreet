import Wallstreet.Model

/-!
# Properties of the tax model

These theorems are what lets the app answer "how much of my growth is lager and how
much is realisation" without double counting or losing money.
-/

namespace Wallstreet

/-! ## Average-cost pool -/

/-- Selling the whole position releases exactly the remaining cost. -/
-- Spec: REA-2
theorem costOf_all (p : Pool) : p.costOf p.qty = p.cost := by
  simp [Pool.costOf]

/-- Selling never loses or invents cost basis. What leaves the pool plus what stays
is what was there. -/
-- Spec: REA-1
theorem sell_conserves_cost (p : Pool) (q : Qty) :
    (p.sell q).cost + p.costOf q = p.cost := by
  simp [Pool.sell]

/-- For a valid partial sale, the released cost basis lies between 0 and the pool's
cost. -/
-- Spec: REA-3
theorem costOf_bounds (p : Pool) (q : Qty)
    (hq : 0 ≤ q) (hqp : q ≤ p.qty) (hc : 0 ≤ p.cost) :
    0 ≤ p.costOf q ∧ p.costOf q ≤ p.cost := by
  unfold Pool.costOf
  split
  · omega
  · rename_i h
    have hpos : 0 < p.qty := by omega
    constructor
    · exact Int.ediv_nonneg (Int.mul_nonneg hc hq) (Int.le_of_lt hpos)
    · have hmul : p.cost * q ≤ p.cost * p.qty := Int.mul_le_mul_of_nonneg_left hqp hc
      have : p.cost * q / p.qty ≤ p.cost * p.qty / p.qty :=
        Int.ediv_le_ediv hpos hmul
      rwa [Int.mul_ediv_cancel _ (by omega)] at this

/-! ## The accounting identity for realised gains -/

/-- `realised - proceeds - cost + purchases` is invariant under every trade. -/
theorem step_invariant (a : Acc) (t : Trade) :
    let b := step a t
    b.realised - b.proceeds - b.pool.cost + b.purchases =
      a.realised - a.proceeds - a.pool.cost + a.purchases := by
  cases t <;> simp [step, Pool.buy, Pool.sell, Pool.adjust] <;> omega

theorem foldl_invariant (ts : List Trade) (a : Acc) :
    let b := ts.foldl step a
    b.realised - b.proceeds - b.pool.cost + b.purchases =
      a.realised - a.proceeds - a.pool.cost + a.purchases := by
  induction ts generalizing a with
  | nil => simp
  | cons t ts ih =>
    simp only [List.foldl_cons]
    have h1 := ih (step a t)
    have h2 := step_invariant a t
    simp only at h1 h2
    omega

/-- Realised gain = proceeds − purchases + (cost basis at end − cost basis at start). -/
-- Spec: REA-4
theorem realised_identity (p : Pool) (ts : List Trade) :
    let a := runTrades p ts
    a.realised = a.proceeds - a.purchases + a.pool.cost - p.cost := by
  have h := foldl_invariant ts (Acc.start p)
  simp only [runTrades, Acc.start] at *
  omega

/-! ## Growth decomposition -/

/-- **Realisation instruments.** A year's growth splits into the realised gain
(taxed now) and the change in unrealised gain (deferred until sold). -/
-- Spec: RET-2
theorem realisation_growth_split (p : Pool) (ts : List Trade) (vStart vEnd : Money) :
    let a := runTrades p ts
    growth vStart vEnd a = a.realised + ((vEnd - a.pool.cost) - (vStart - p.cost)) := by
  have h := realised_identity p ts
  simp only [growth] at *
  omega

/-- **Lager instruments.** All of a year's growth is taxed that year. -/
-- Spec: RET-3
theorem lager_is_growth (vStart vEnd : Money) (a : Acc) :
    lagerGain vStart vEnd a = growth vStart vEnd a := rfl

/-- In `analyseYear`, a realisation instrument with known values satisfies the
growth split, stated on the fields the app reports. -/
-- Spec: RET-2
theorem analyseYear_realisation_split (i : Instrument) (y : Nat) (p : Pool)
    (hr : i.regime = .realisation) (s e : Money)
    (_hs : (analyseYear i y p).valueStart = some s)
    (_he : (analyseYear i y p).valueEnd = some e) :
    let r := analyseYear i y p
    e + r.proceeds - s - r.purchases
      = r.realised + ((e - r.pool.cost) - (s - p.cost)) := by
  have h := realisation_growth_split p (yearTrades i y) s e
  simp only [analyseYear, hr] at *
  simp only [growth] at h
  omega

/-! ## Corporate actions -/

/-- Taking units out at their average cost realises nothing. -/
-- Spec: CA-3
theorem sell_at_cost_realises_nothing (p : Pool) (q : Qty) :
    (step (Acc.start p) (.sell q (p.costOf q))).realised = 0 := by
  simp [step, Acc.start]

/-- Allocation over the in-legs of an exchange distributes exactly the cost taken
out: no øre is created or lost. -/
-- Spec: CA-4
theorem alloc_sum (c t : Int) (x : String × Int) (xs : List (String × Int)) :
    ((alloc c t (x :: xs)).map (·.2.2)).sum = c := by
  induction xs generalizing c t x with
  | nil => simp [alloc]
  | cons y ys ih =>
    obtain ⟨i, q⟩ := x
    simp only [alloc, List.map_cons, List.sum_cons]
    rw [ih]
    omega

/-- Dividends and adjustments leave the accounting identity intact; it is
already covered by `step_invariant`. Dividends are income on top of growth. -/
def totalReturn (vStart vEnd : Money) (a : Acc) : Money :=
  growth vStart vEnd a + a.dividends

/-- Lager gains telescope: summed over consecutive years, they equal the final
value plus all cash taken out minus the starting value and all cash put in. Nothing
is taxed twice and nothing escapes. -/
-- Spec: LAG-3
theorem lager_telescopes (s : Money) (ys : List LagerYear) :
    lagerTotal s ys =
      lastValue s ys - s + (ys.map (·.2.1)).sum - (ys.map (·.2.2)).sum := by
  induction ys generalizing s with
  | nil => simp [lagerTotal, lastValue]
  | cons y ys ih =>
    obtain ⟨e, pr, pu⟩ := y
    simp only [lagerTotal, lastValue, List.map_cons, List.sum_cons, ih e]
    omega

end Wallstreet

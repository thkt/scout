import Std

namespace Scout.YamlScalar

-- Every token is a complete UTF-8 scalar or one complete ASCII escape.
def digit (n : Nat) : UInt8 :=
  let d := n % 16
  UInt8.ofNat (if d < 10 then 48 + d else 55 + d)

def escape (c : Char) : List UInt8 :=
  let n := c.toNat
  if n = 0 then [] else if n = 92 || n = 34 then [92, UInt8.ofNat n]
  else if n = 10 then [92, 110] else if n = 13 then [92, 114]
  else if n = 9 then [92, 116]
  else if n < 32 || (127 ≤ n && n ≤ 159) then [92, 120, digit (n/16), digit n]
  else if n = 0x2028 || n = 0x2029 || n = 0xFFFE || n = 0xFFFF then
    [92, 117, digit (n/4096), digit (n/256), digit (n/16), digit n]
  else (String.singleton c).toUTF8.toList

def ellipsis : List UInt8 := [0xe2, 0x80, 0xa6]

-- The first pass selects complete input scalars as floor_char_boundary does.
-- The second pass accepts a token only when all its escaped bytes fit.
def fit (cost : α → Nat) : Nat → List α → List α
  | _, [] => []
  | room, x :: xs =>
    if cost x ≤ room then x :: fit cost (room - cost x) xs else []

theorem fit_cost (cost : α → Nat) (xs : List α) (room : Nat) :
    ((fit cost room xs).map cost).sum ≤ room := by
  induction xs generalizing room with
  | nil => simp [fit]
  | cons x xs ih =>
    by_cases h : cost x ≤ room
    · simp only [fit, ite_eq_left h, List.map_cons, List.sum_cons]
      have := ih (room - cost x)
      omega
    · simp [fit, h]

theorem fit_preserves_fitting (cost : α → Nat) (xs : List α) (room : Nat)
    (fits : (xs.map cost).sum ≤ room) : fit cost room xs = xs := by
  induction xs generalizing room with
  | nil => rfl
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons] at fits
    have hx : cost x ≤ room := by omega
    simp [fit, hx, ih (room - cost x) (by omega)]

def sourcePrefix (xs : List Char) (sourceCap encodedCap : Nat) : List Char :=
  fit (fun c => (escape c).length) encodedCap (fit Char.utf8Size sourceCap xs)

def field (xs : List Char) (sourceCap encodedCap : Nat) : List UInt8 :=
  let kept := sourcePrefix xs sourceCap encodedCap
  kept.flatMap escape ++ (if kept.length < xs.length then ellipsis else [])

theorem escaped_field_bound (xs : List Char) (sourceCap encodedCap : Nat) :
    (field xs sourceCap encodedCap).length ≤ encodedCap + 3 := by
  have h := fit_cost (fun c => (escape c).length) (fit Char.utf8Size sourceCap xs) encodedCap
  change ((sourcePrefix xs sourceCap encodedCap).map (fun c => (escape c).length)).sum ≤ encodedCap at h
  simp only [field, List.length_append, List.length_flatMap]
  split <;> simp_all [ellipsis] <;> omega

-- This also describes the whole-field writer whenever output allocation succeeds.
theorem whole_field (xs : List Char) (sourceCap encodedCap : Nat)
    (raw : (xs.map Char.utf8Size).sum ≤ sourceCap)
    (encoded : (xs.flatMap escape).length ≤ encodedCap) :
    field xs sourceCap encodedCap = xs.flatMap escape := by
  rw [List.length_flatMap] at encoded
  simp [field, sourcePrefix, fit_preserves_fitting _ _ _ raw,
    fit_preserves_fitting _ _ _ encoded]

example : 3 * (900 + 3) < 4500 := by decide
example : escape (Char.ofNat 12) = [92,120,48,67] := by decide
example : escape (Char.ofNat 0x85) = [92,120,56,53] := by decide
example : escape (Char.ofNat 0xFFFF) = [92,117,70,70,70,70] := by decide
example : (['a', 'b'] : List Char).flatMap escape =
    ['a', Char.ofNat 0, 'b'].flatMap escape := by
  have zero : escape (Char.ofNat 0) = [] := by decide
  simp [List.flatMap_cons, zero]

-- Neither budget follows from the other at the production ratio.
set_option maxRecDepth 4096 in
theorem discarded_nuls_still_use_source_budget :
    let xs := List.replicate 451 (Char.ofNat 0)
    field xs 450 900 = ellipsis ∧ field xs 451 900 = [] := by decide

set_option maxRecDepth 4096 in
theorem controls_can_exceed_encoded_budget :
    let xs := List.replicate 226 (Char.ofNat 1)
    (sourcePrefix xs 450 900).length = 225 ∧
    (sourcePrefix xs 450 904).length = 226 := by decide

end Scout.YamlScalar

namespace Scout.YamlMarkers

-- track_fence only installs markers of width ≥ 3. For a closed scanner the
-- empty portion of an LF chunk has no opener; for an open scanner its zero
-- marker bytes cannot meet the opening width. Split CRLF therefore consumes
-- its second delimiter byte without changing fence state or marker content.
def emptyChunk (state : Option Nat) : Option Nat :=
  match state with
  | none => none
  | some width => if width ≤ 0 then none else some width

theorem crlf_empty_chunk_preserves (state : Option Nat)
    (opened : ∀ w, state = some w → 3 ≤ w) : emptyChunk state = state := by
  cases state with
  | none => rfl
  | some w => simpa [emptyChunk] using (show ¬ w ≤ 0 from by have := opened w rfl; omega)

-- The lexer supplies the line's byte offset, its candidate opening marker
-- and whether it closes the currently open marker. A Nat stands for a
-- marker together with its width. When inside a fence, an opener is ignored.
structure Line where
  offset : Nat
  opener : Option Nat
  closes : Bool

def separate (state : Option Nat × Nat) (line : Line) : Option Nat × Nat :=
  match state.1 with
  | none => (line.opener, line.offset)
  | some marker => (if line.closes then none else some marker, state.2)

def located (state : Option (Nat × Nat)) (line : Line) : Option (Nat × Nat) :=
  match state with
  | none => line.opener.map (line.offset, ·)
  | some openFence => if line.closes then none else some openFence

def pack (state : Option Nat × Nat) := state.1.map (state.2, ·)

theorem opener_location_agrees (lines : List Line) (state : Option Nat × Nat) :
    pack (lines.foldl separate state) = lines.foldl located (pack state) := by
  induction lines generalizing state with
  | nil => rfl
  | cons line rest ih =>
    simp only [List.foldl_cons, ih]
    obtain ⟨marker, start⟩ := state
    cases marker <;> cases h : line.closes <;> simp [pack, separate, located, h]

def readmeScan (force : Line → Bool) (state : Option (Nat × Nat)) :
    List Line → Option (Nat × Nat) × List Bool
  | [] => (state, [])
  | line :: rest =>
    let next := readmeScan force (located state line) rest
    let outside := state.isNone && line.opener.isNone
    (next.1, (outside || force line) :: next.2)

-- Set all to the final scanner's isSome. Forcing every line before rendering
-- then gives the same decisions as overriding all marks after the scan.
theorem readme_deferred_override (lines : List Line) (force : Line → Bool)
    (state : Option (Nat × Nat)) (all : Bool) :
    readmeScan (fun l => all || force l) state lines =
      (lines.foldl located state, (readmeScan force state lines).2.map (all || ·)) := by
  induction lines generalizing state with
  | nil => simp [readmeScan]
  | cons line rest ih =>
    simp only [readmeScan, List.foldl_cons, List.map_cons]
    rw [ih (located state line)]
    cases all <;> simp

-- A selected marker consumes its classified span. All other bytes, including
-- retained suffixes and line endings, form runs of verbatim input.
inductive Fragment where
  | copy (bytes : List UInt8)
  | marker

def perFragment : Fragment → List UInt8
  | .copy bytes => bytes
  | .marker => [42, 42, 42]

def flushGaps (pending : List UInt8) : List Fragment → List UInt8
  | [] => pending
  | .copy bytes :: rest => flushGaps (pending ++ bytes) rest
  | .marker :: rest => pending ++ [42, 42, 42] ++ flushGaps [] rest

theorem flush_gaps_agrees (fragments : List Fragment) (pending : List UInt8) :
    flushGaps pending fragments = pending ++ fragments.flatMap perFragment := by
  induction fragments generalizing pending with
  | nil => simp [flushGaps]
  | cons f rest ih =>
    cases f <;> simp [flushGaps, perFragment, ih, List.append_assoc]

end Scout.YamlMarkers

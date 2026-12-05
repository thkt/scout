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
  induction room, xs using fit.induct cost <;> simp [fit, *] <;> omega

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

-- truncate_and_reneutralize and the fetched report body rewrite from the line
-- where the Markdown parser opened the fence that the cut left unclosed. Selecting lines by position gives the same
-- lines as rewriting the suffix that starts at that line.
theorem rewrite_from_opener (rewrite : α → α) (before after : List α) :
    (before ++ after).mapIdx (fun i line => if before.length ≤ i then rewrite line else line) =
      before ++ after.map rewrite := by
  rw [List.mapIdx_append]
  congr 1
  · exact List.ext_getElem (by simp) fun i h _ => by
      have : ¬ before.length ≤ i := by simpa using h
      simp [this]
  · simp [List.mapIdx_eq_iff]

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

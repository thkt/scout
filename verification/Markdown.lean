import Std

namespace Scout.Markdown

-- Scan backwards from the UTF-8 floor at the byte budget. Distances are byte
-- offsets from that floor; none selects the full available UTF-8 prefix.
def nearestDelimiter : List UInt8 → Option Nat
  | [] => none
  | b :: rest => if b = 10 ∨ b = 13 then some 0 else Nat.succ <$> nearestDelimiter rest

-- Reference scan checks the following source byte at every CR, including when
-- that byte lies beyond the available prefix.
def nearestComplete : List UInt8 → Option UInt8 → Option Nat
  | [], _ => none
  | b :: rest, next =>
    if b = 10 ∨ (b = 13 ∧ next ≠ some 10) then some 0
    else Nat.succ <$> nearestComplete rest (some b)

theorem scan_agrees_after_non_lf (rev : List UInt8) (next : Option UInt8)
    (notLF : next ≠ some 10) : nearestComplete rev next = nearestDelimiter rev := by
  induction rev generalizing next with
  | nil => rfl
  | cons b bs ih =>
    by_cases lf : b = 10 <;> by_cases cr : b = 13 <;>
      simp [nearestComplete, nearestDelimiter, lf, cr, notLF, ih]

-- Rust discards just the final CR of a split CRLF before searching for the
-- nearest CR or LF. Interior CRLF pairs require no lookahead in this search.
def cutDistance : List UInt8 → Option UInt8 → Option Nat
  | [], _ => none
  | b :: rest, next => if b = 13 ∧ next = some 10 then Nat.succ <$> nearestDelimiter rest
                       else nearestDelimiter (b :: rest)

theorem cut_prefers_complete (rev : List UInt8) (next : Option UInt8) :
    cutDistance rev next = nearestComplete rev next := by
  cases rev with
  | nil => rfl
  | cons b bs =>
    by_cases lf : b = 10 <;> by_cases cr : b = 13 <;> by_cases n : next = some 10 <;>
      simp [cutDistance, nearestComplete, nearestDelimiter, lf, cr, n, scan_agrees_after_non_lf]

-- Model the link formatter's explicit escape alphabet. The surrounding
-- CommonMark parser also recognizes other inline syntax; delimiter roundtrip
-- here makes no claim about arbitrary Markdown parsing.
def mark (inlineText reference : Bool) (b : UInt8) :=
  [92, 91, 93, 40, 41].contains b || (reference && b == 38) || (inlineText && (b == 124 || b == 60))

def foldLine (b : UInt8) : UInt8 := if b = 10 ∨ b = 13 then 32 else b

-- Tag each byte with the result of the reference lookahead. Decoding works
-- for any such tags, including when adjacent ampersands have different tags.
def escaped (inlineText : Bool) (item : UInt8 × Bool) :=
  if mark inlineText item.2 item.1 then [92, item.1] else [foldLine item.1]

def readEscapes : List UInt8 → List UInt8
  | 92 :: x :: rest => x :: readEscapes rest
  | x :: rest => x :: readEscapes rest
  | [] => []

theorem read_escaped (inlineText : Bool) (xs : List (UInt8 × Bool)) :
    readEscapes (xs.flatMap (escaped inlineText)) = xs.map (fun item => foldLine item.1) := by
  induction xs with
  | nil => rfl
  | cons item bs ih =>
    obtain ⟨b, reference⟩ := item
    by_cases h : mark inlineText reference b = true
    · have nlf : b ≠ 10 := by rintro rfl; cases inlineText <;> cases reference <;> simp [mark] at h
      have ncr : b ≠ 13 := by rintro rfl; cases inlineText <;> cases reference <;> simp [mark] at h
      simp [escaped, h, readEscapes, ih, foldLine, nlf, ncr]
    · have nback : b ≠ 92 := by rintro rfl; cases inlineText <;> cases reference <;> simp [mark] at h
      have single : foldLine b ≠ 92 := by unfold foldLine; split <;> simp_all
      simp [escaped, h, readEscapes, single, ih]

end Scout.Markdown

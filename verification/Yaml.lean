import Std

namespace Scout.YamlScalar

-- Work on UTF-8 bytes after floor_char_boundary. All escape tokens are ASCII;
-- replacing their bytes commutes with emitting every other UTF-8 scalar unchanged.
def escape (b : UInt8) : List UInt8 :=
  if b = 0 then [] else if b = 92 || b = 34 then [92, b]
  else if b = 10 then [92, 110] else if b = 13 then [92, 114]
  else if b = 9 then [92, 116] else [b]

def ellipsis : List UInt8 := [0xe2, 0x80, 0xa6]

theorem stream_eq_staged (kept : List UInt8) (cut : Bool) :
    (kept ++ (if cut then ellipsis else [])).flatMap escape =
      kept.flatMap escape ++ (if cut then ellipsis else []) := by
  cases cut <;> simp [List.flatMap_append, ellipsis, escape]

theorem escaped_field_bound (kept : List UInt8) (cut : Bool) :
    (kept.flatMap escape ++ (if cut then ellipsis else [])).length ≤
      2 * kept.length + (if cut then 3 else 0) := by
  have h : (kept.flatMap escape).length ≤ 2 * kept.length := by
    induction kept with
    | nil => simp
    | cons b bs ih =>
      have hb : (escape b).length ≤ 2 := by
        unfold escape
        split <;> (repeat' split) <;> simp
      simp only [List.flatMap_cons, List.length_append, List.length_cons]
      omega
  cases cut <;> simp_all [ellipsis]

example : ([97, 98] : List UInt8).flatMap escape = [97, 0, 98].flatMap escape := by decide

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

end Scout.YamlMarkers

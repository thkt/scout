namespace Scout.Byline

-- Candidates have already passed the article/header selector. The text is
-- whitespace-normalized and the length is in UTF-8 bytes.
structure Signature where
  text : String
  hasBreak : Bool

def resolve (metadata : Option String) (articles : Nat) (signatures : List Signature) :=
  match metadata, articles, signatures with
  | some author, _, _ => some author
  | none, 1, [s] =>
    if !s.hasBreak && 0 < s.text.utf8ByteSize && s.text.utf8ByteSize ≤ 512 then some s.text else none
  | _, _, _ => none

theorem metadata_wins (author : String) (n : Nat) (ss : List Signature) :
    resolve (some author) n ss = some author := by
  simp [resolve]

theorem fallback_iff (n : Nat) (ss : List Signature) (author : String) :
    resolve none n ss = some author ↔
      n = 1 ∧ ss = [⟨author, false⟩] ∧ 0 < author.utf8ByteSize ∧ author.utf8ByteSize ≤ 512 := by
  match n, ss with
  | 0, _ | _ + 2, _ | 1, [] | 1, _ :: _ :: _ => simp [resolve]
  | 1, [⟨name, hasBreak⟩] =>
    cases hasBreak <;> by_cases same : name = author <;> simp [resolve, same]

end Scout.Byline

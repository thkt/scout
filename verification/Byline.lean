namespace Scout.Byline

def suppressed : String := "scout-suppressed-byline"

structure Outcome where
  byline : Option String
  reparsed : Bool
  deriving DecidableEq

def resolve (first : Option String) (metadata found matched repeated : Bool)
    (second : Option String) : Outcome :=
  if first.isSome && !metadata && found && matched && repeated then
    ⟨second.filter (· != suppressed), true⟩
  else
    ⟨first, false⟩

theorem reparse_iff (first : Option String) (metadata found matched repeated : Bool)
    (second : Option String) :
    (resolve first metadata found matched repeated second).reparsed = true ↔
      first.isSome = true ∧ metadata = false ∧ found = true ∧ matched = true ∧
        repeated = true := by
  cases first <;> cases metadata <;> cases found <;> cases matched <;> cases repeated <;>
    simp [resolve]

theorem metadata_byline_kept (first : Option String) (found matched repeated : Bool)
    (second : Option String) :
    resolve first true found matched repeated second = ⟨first, false⟩ := by
  simp [resolve]

theorem missing_candidate_keeps_first (first : Option String) (metadata matched repeated : Bool)
    (second : Option String) :
    (resolve first metadata false matched repeated second).byline = first := by
  simp [resolve]

theorem reparsed_byline (first : Option String) (metadata found matched repeated : Bool)
    (second : Option String)
    (reparsed : (resolve first metadata found matched repeated second).reparsed = true) :
    (resolve first metadata found matched repeated second).byline =
      if second = some suppressed then none else second := by
  obtain ⟨present, fromBody, hit, same, repeats⟩ :=
    (reparse_iff first metadata found matched repeated second).mp reparsed
  subst fromBody hit same repeats
  cases second with
  | none => simp [resolve, present]
  | some value =>
    by_cases injected : value = suppressed
    · subst injected; simp [resolve, present]
    · simp [resolve, present, injected]

theorem never_emits_suppressed (first : Option String) (metadata found matched repeated : Bool)
    (second : Option String) (notInjected : first ≠ some suppressed) :
    (resolve first metadata found matched repeated second).byline ≠ some suppressed := by
  unfold resolve
  split
  · cases second with
    | none => simp
    | some value =>
      by_cases injected : value = suppressed
      · subst injected; simp
      · simp [injected]
  · exact notInjected

end Scout.Byline

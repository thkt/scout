namespace Scout.RepoRead

-- Before the primary request completes, a deadline is a timeout. After a
-- missing-file response, optional work can contribute hints to that same path.
inductive Outcome where
  | timeout
  | missing (path : String) (hints : List String)
  | other
  deriving DecidableEq

inductive Phase where
  | requesting
  | lookingUp (path : String)
  | finished (outcome : Outcome)
  deriving DecidableEq

inductive Event where
  | waited
  | fileMissing (path : String)
  | otherFileResult
  | hints (paths : List String)
  | deadline

def step : Phase → Event → Phase
  | .requesting, .fileMissing p => .lookingUp p
  | .requesting, .otherFileResult => .finished .other
  | .requesting, .deadline => .finished .timeout
  | .lookingUp p, .hints paths => .finished (.missing p paths)
  | .lookingUp p, .deadline => .finished (.missing p [])
  | phase, _ => phase

def knowsMissing (p : String) : Phase → Prop
  | .lookingUp q | .finished (.missing q _) => p = q
  | _ => False

theorem known_missing_survives (p : String) (phase : Phase) (events : List Event)
    (known : knowsMissing p phase) : knowsMissing p (events.foldl step phase) := by
  induction events generalizing phase with
  | nil => exact known
  | cons e rest ih =>
    apply ih
    cases phase with
    | requesting => contradiction
    | lookingUp q => cases e <;> exact known
    | finished result => cases e <;> exact known

theorem deadline_at_each_stage (p : String) :
    step .requesting .deadline = .finished .timeout ∧
    step (.lookingUp p) .deadline = .finished (.missing p []) := ⟨rfl, rfl⟩

-- Candidate scoring sees only readable blob paths from the checked tree.
theorem candidate_tree_bound (entries : List α) (isBlob readable : α → Bool) (cap : Nat)
    (bounded : entries.length ≤ cap) :
    ((entries.filter isBlob).filter readable).length ≤ cap :=
  Nat.le_trans (List.length_filter_le ..) (Nat.le_trans (List.length_filter_le ..) bounded)

end Scout.RepoRead

namespace Scout.RepoOverview

-- After decoding, only the empty text suppresses the README section.
def visibleReadme (decoded : Except ε String) : Except ε (Option String) :=
  decoded.map fun text => if text = "" then none else some text

theorem readme_absent_iff (decoded : Except ε String) :
    visibleReadme decoded = .ok none ↔ decoded = .ok "" := by
  cases decoded with
  | error e => simp [visibleReadme, Except.map]
  | ok text => by_cases empty : text = "" <;> simp [visibleReadme, Except.map, empty]

theorem readme_view_preserves_decoded (decoded : Except ε String) :
    (visibleReadme decoded).map (fun text => text.getD "") = decoded := by
  cases decoded with
  | error e => rfl
  | ok text => by_cases empty : text = "" <;> simp [visibleReadme, Except.map, empty]

end Scout.RepoOverview

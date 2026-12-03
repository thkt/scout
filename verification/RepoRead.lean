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

-- Logical GitHub requests. A missing default reply represents a failed
-- metadata request. Individual HTTP retries are handled by the retry policy.
inductive TreeRequest where
  | metadata
  | tree (refName : String)
  deriving DecidableEq

def treeRequests (explicit defaultReply : Option String) : List TreeRequest :=
  match explicit with
  | some name => [.tree name]
  | none => match defaultReply with
    | none => [.metadata]
    | some name => [.metadata, .tree name]

theorem tree_request_order (explicit defaultReply : Option String) :
    treeRequests explicit defaultReply =
      (if explicit.isNone then [.metadata] else []) ++
        (explicit.or defaultReply).toList.map TreeRequest.tree := by
  cases explicit <;> cases defaultReply <;> rfl

end Scout.RepoRead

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
  apply events.foldlRecOn step known
  intro state preserved event _
  cases state <;> cases event <;> first | exact preserved | contradiction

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

-- The CLI checks an explicit ref before issuing requests. A metadata reply
-- can supply a branch that the same CLI would reject as an override.
theorem rejected_ref_only_from_metadata (accepts : String → Bool) (explicit reply : Option String)
    (name : String) (rejected : accepts name = false) :
    TreeRequest.tree name ∈ (if explicit.all accepts then treeRequests explicit reply else []) ↔
      explicit = none ∧ reply = some name := by
  cases explicit <;> cases reply <;> grind [treeRequests]

-- A key ranks a candidate by distance and then input position. Inserting
-- into the retained prefix suffices even if smaller keys arrive later.
private def insertKey (x : Nat) : List Nat → List Nat
  | [] => [x]
  | y :: ys => if x ≤ y then x :: y :: ys else y :: insertKey x ys

private theorem insert_prefix (k x : Nat) (xs : List Nat) :
    (insertKey x (xs.take k)).take k = (insertKey x xs).take k := by
  induction k generalizing xs with
  | zero => simp
  | succ k ih =>
    cases xs with
    | nil => rfl
    | cons y ys =>
      by_cases le : x ≤ y
      · cases k <;> simp [insertKey, le, List.take_take]
      · simp [insertKey, le, ih]

theorem bounded_ranking_matches_full (k : Nat) (keys initial : List Nat) :
    keys.foldl (fun kept x => (insertKey x kept).take k) (initial.take k) =
      (keys.foldl (fun all x => insertKey x all) initial).take k := by
  apply List.foldl_hom (List.take k)
  intro kept x
  exact insert_prefix k x kept

-- At most 4,096 entries reach the matcher. This representation gives the
-- model the lexicographic comparison used by Rust without sorting path text.
theorem rank_orders_distance_then_position (d e i j : Nat) (hi : i < 4096) (hj : j < 4096) :
    d * 4096 + i < e * 4096 + j ↔ d < e ∨ (d = e ∧ i < j) := by omega

-- partition_point compares only distances: every retained candidate arrived
-- before the new one, including when the two paths have equal distance.
theorem earlier_rank_precedes (d e i j : Nat) (earlier : i < j) (bounded : j < 4096) :
    d * 4096 + i < e * 4096 + j ↔ d ≤ e := by omega

theorem bounded_ranking_count (k : Nat) (keys initial : List Nat) :
    (keys.foldl (fun kept x => (insertKey x kept).take k) (initial.take k)).length ≤ k := by
  rw [bounded_ranking_matches_full]
  simp [Nat.min_le_left]

end Scout.RepoRead

namespace Scout.RepoRead

def pinnedTree (requested : Option String) (resolve : String → Option String) :=
  let name := requested.getD "HEAD"
  (name, (resolve name).elim [] (fun sha => treeRequests (some sha) none))

theorem pinned_tree_or_stop (requested : Option String) (resolve : String → Option String) :
    (pinnedTree requested resolve).2 =
      ((resolve (requested.getD "HEAD")).toList.map TreeRequest.tree) := by
  simp only [pinnedTree]
  cases resolve (requested.getD "HEAD") <;> rfl

theorem read_link_range (start stop total : Nat) :
    (start ≤ min stop total ↔ start ≤ stop ∧ start ≤ total) ∧
    (start > total → ¬ start ≤ min stop total) := by omega

end Scout.RepoRead

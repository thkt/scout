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

-- The CLI checks an explicit ref before issuing requests. A metadata reply
-- can supply a branch that the same CLI would reject as an override.
theorem rejected_ref_only_from_metadata (accepts : String → Bool) (explicit reply : Option String)
    (name : String) (rejected : accepts name = false) :
    TreeRequest.tree name ∈ (if explicit.all accepts then treeRequests explicit reply else []) ↔
      explicit = none ∧ reply = some name := by
  cases explicit with
  | none => cases reply <;> simp [treeRequests, eq_comm]
  | some arg =>
    by_cases ok : accepts arg = true
    · have different : name ≠ arg := fun eq => by simp_all
      simp [treeRequests, ok, different]
    · simp [ok]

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
  induction keys generalizing initial with
  | nil => rfl
  | cons x xs ih =>
    simp only [List.foldl_cons, insert_prefix]
    exact ih _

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

-- An omitted upper bound used to take the counted file length. Using the
-- largest representable index instead gives the same rows at every start.
theorem open_range_takes_the_same_rows (rows : List α) (limit start : Nat)
    (fits : rows.length ≤ limit) :
    ((rows.take limit).drop start) = ((rows.take rows.length).drop start) := by
  simp [List.take_of_length_le fits]

end Scout.RepoRead

namespace Scout.RepoRead.DistanceRows

-- A Row is a function from column indices to distances. The slot layout
-- gives the whole row selected by each of the three fixed column slots.
inductive Slot where | first | second | third deriving DecidableEq

def next : Slot → Slot
  | .first => .second
  | .second => .third
  | .third => .first

def logical (slots : Slot → Row) (older : Slot) : Row × Row :=
  (slots older, slots (next older))

def advanceSlots (step : Row → Row → Row) (slots : Slot → Row) (older : Slot) :
    Slot → Row :=
  fun slot => if slot = next (next older)
    then step (slots older) (slots (next older)) else slots slot

def logicalRun : List (Row → Row → Row) → Row × Row → Row × Row
  | [], pair => pair
  | step :: rest, (a, b) => logicalRun rest (b, step a b)

def slotRun : List (Row → Row → Row) → (Slot → Row) → Slot → Row × Row
  | [], slots, older => logical slots older
  | step :: rest, slots, older => slotRun rest (advanceSlots step slots older) (next older)

theorem same_rows_after_any_rotation (steps : List (Row → Row → Row))
    (slots : Slot → Row) (older : Slot) :
    slotRun steps slots older = logicalRun steps (logical slots older) := by
  induction steps generalizing slots older with
  | nil => rfl
  | cons step rest ih =>
    simp only [slotRun, ih]
    cases older <;> rfl

-- The first nonempty row has no transposition predecessor. Only the seeded
-- row is observable when the allocation is reused from a previous candidate.
theorem reused_slots_agree (first : Row → Row) (steps : List (Row → Row → Row))
    (a b : Slot → Row) (seed : a .second = b .second) :
    slotRun ((fun _ row => first row) :: steps) a .first =
    slotRun ((fun _ row => first row) :: steps) b .first := by
  simp only [same_rows_after_any_rotation, logical, next, logicalRun, seed]

end Scout.RepoRead.DistanceRows

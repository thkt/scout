import Std

namespace Scout.Slack

-- Messages are the timestamps that survived pagination. Missing timestamps are
-- preserved as none, but a permalink always names a concrete timestamp.
-- Timestamp keys represent exact strings, including their spelling. The
-- history query uses latest + inclusive with limit 1, so its first row can
-- be older than the requested permalink. Only its own root may start a
-- replies request, and only when it has a strictly positive reply_count.
def historyNeedsReplies (ts : Nat) (firstRow : Option (Option Nat × Option Nat)) : Bool :=
  firstRow.any fun (key, count) => key == some ts && decide (0 < count.getD 0)

theorem history_needs_replies_iff (ts firstRow) :
    historyNeedsReplies ts firstRow = true ↔
      ∃ count, firstRow = some (some ts, some count) ∧ 0 < count := by
  cases firstRow with
  | none => simp [historyNeedsReplies]
  | some pair =>
    obtain ⟨key, count⟩ := pair
    cases count <;> simp [historyNeedsReplies, and_assoc]

inductive Truncation where
  | pageCap | missingCursor
  deriving DecidableEq

inductive Target where
  | found (index : Nat)
  | emptyHistory
  | absent
  | incomplete (reason : Truncation)
  deriving DecidableEq

def target (rows : List (Option Nat)) (ts : Nat) (stop : Option Truncation) : Target :=
  match rows.idxOf? (some ts) with
  | some i => .found i
  | none => match stop with
    | some reason => .incomplete reason
    | none => if rows.isEmpty then .emptyHistory else .absent

theorem found_iff (rows ts stop i) :
    target rows ts stop = .found i ↔ rows.idxOf? (some ts) = some i := by
  unfold target
  cases rows.idxOf? (some ts) <;> cases stop <;> simp_all <;> split <;> simp

theorem incomplete_iff (rows ts stop reason) :
    target rows ts stop = .incomplete reason ↔
      rows.idxOf? (some ts) = none ∧ stop = some reason := by
  unfold target
  cases rows.idxOf? (some ts) <;> cases stop <;> simp_all <;> split <;> simp

-- The old empty-page guard discarded the termination reason before searching
-- for the target. Slack can advertise more replies on a page with no messages.
example : (if ([] : List (Option Nat)).isEmpty then Target.emptyHistory
           else target [] 1 (some .missingCursor)) ≠ target [] 1 (some .missingCursor) := by decide

end Scout.Slack

namespace Scout.Slack.Mentions

-- A token carries its byte offset. The lexer recognizes the two-byte opener
-- "<@", the one-byte closer ">", and other text. No delimiter overlaps another.
inductive Token where
  | opener (offset : Nat)
  | closer (offset : Nat)
  | text

def scan (start : Option Nat) : List Token → List (Nat × Nat)
  | [] => []
  | .text :: ts => scan start ts
  | .opener p :: ts => scan (start.or (some p)) ts
  | .closer p :: ts => (start.map (fun s => (s, p))).toList ++ scan none ts

-- The split iterator sees zero or more closed chunks and an unterminated tail.
-- Inside a chunk only opener positions matter. none stands for other text.
def tokens (xs : List (Option Nat)) :=
  xs.map fun x => x.elim Token.text Token.opener

theorem scan_chunk (xs : List (Option Nat)) (start : Option Nat) (rest : List Token) :
    scan start (tokens xs ++ rest) = scan (start.or (xs.findSome? id)) rest := by
  induction xs generalizing start with
  | nil => cases start <;> rfl
  | cons x xs ih =>
    unfold tokens at ih
    cases x <;> cases start <;> simp [tokens, scan, List.findSome?, ih, Option.or]

structure Chunk where
  body : List (Option Nat)
  closeAt : Nat

def flatten (chunks : List Chunk) (tail : List (Option Nat)) : List Token :=
  chunks.flatMap (fun c => tokens c.body ++ [.closer c.closeAt]) ++ tokens tail

def spans (chunks : List Chunk) : List (Nat × Nat) :=
  chunks.filterMap fun c => (c.body.findSome? id).map (fun s => (s, c.closeAt))

theorem split_preserves_spans (chunks : List Chunk) (tail : List (Option Nat)) :
    scan none (flatten chunks tail) = spans chunks := by
  induction chunks with
  | nil =>
    change scan none (tokens tail) = []
    simpa [scan] using scan_chunk tail none []
  | cons c cs ih =>
    change scan none ((tokens c.body ++ [.closer c.closeAt] ++ _) ++ _) = _
    simp only [List.append_assoc]
    rw [scan_chunk]
    change scan (c.body.findSome? id) (.closer c.closeAt :: flatten cs tail) = spans (c :: cs)
    rw [scan, ih]
    simp only [spans, List.filterMap_cons]
    cases c.body.findSome? id <;> rfl

end Scout.Slack.Mentions

namespace Scout.Slack

-- Each newly inserted ID gets its rank in the authors-then-mentions stream.
-- Duplicates never reach this selection. We keep scanning after the cap so
-- the warning can report the full number of distinct IDs.
def withinCap (cap rank : Nat) : List α → List α
  | [] => []
  | x :: xs =>
    let rest := withinCap cap (rank + 1) xs
    if rank < cap then x :: rest else rest

theorem lookup_prefix (cap rank : Nat) (ids : List α) :
    withinCap cap rank ids = ids.take (cap - rank) := by
  induction ids generalizing rank with
  | nil => simp [withinCap]
  | cons x xs ih =>
    simp only [withinCap, ih]
    by_cases h : rank < cap
    · have slots : cap - rank = (cap - (rank + 1)) + 1 := by omega
      simp [h, slots]
    · have empty : cap - rank = 0 := by omega
      have later : cap - (rank + 1) = 0 := by omega
      simp [h, empty, later]

end Scout.Slack

namespace Scout.Slack.Pagination

inductive Stop where
  | complete | missingCursor | apiError

-- A page returns none only if it asks for another page with a usable cursor.
-- In the output, none means the budget ran out before a terminal observation.
def readPages : Nat → Nat → (Nat → Option Stop) → Nat × Option Stop
  | 0, _, _ => (0, none)
  | fuel + 1, page, observe =>
    match observe page with
    | some stop => (1, some stop)
    | none =>
      let rest := readPages fuel (page + 1) observe
      (rest.1 + 1, rest.2)

theorem budget_and_first_stop (fuel page : Nat) (observe : Nat → Option Stop) :
    (readPages fuel page observe).1 ≤ fuel ∧
    (readPages fuel page observe).2 = (List.range' page fuel).findSome? observe := by
  induction fuel generalizing page with
  | zero => simp [readPages, List.range']
  | succ fuel ih =>
    have next := ih (page + 1)
    cases h : observe page <;> simp_all [readPages, List.range']

theorem exact_page_count (fuel page : Nat) (observe : Nat → Option Stop) :
    (readPages fuel page observe).1 =
      ((List.range' page fuel).takeWhile (fun i => (observe i).isNone)).length +
      (readPages fuel page observe).2.isSome.toNat := by
  induction fuel generalizing page with
  | zero => rfl
  | succ fuel ih =>
    cases h : observe page with
    | some stop => simp [readPages, List.range', h]
    | none =>
      simp [readPages, List.range', h, ih (page + 1), Nat.add_right_comm]

theorem exhausted_iff (fuel page : Nat) (observe : Nat → Option Stop) :
    (readPages fuel page observe).2 = none ↔
      ∀ i ∈ List.range' page fuel, observe i = none := by
  rw [(budget_and_first_stop fuel page observe).2]
  simp

theorem stop_on_last_page (prior page : Nat) (stop : Stop) :
    readPages (prior + 1) page (fun i => if i = page + prior then some stop else none) =
      (prior + 1, some stop) := by
  induction prior generalizing page with
  | zero => simp [readPages]
  | succ n ih =>
    have different : page ≠ page + (n + 1) := by omega
    have last : page + (n + 1) = page + 1 + n := by omega
    rw [readPages]
    simp only [different, ↓reduceIte]
    simp only [last, ih]

-- Reaching the page count alone cannot identify truncation.
example : readPages 50 0 (fun i => if i = 49 then some .missingCursor else none) =
    (50, some .missingCursor) := rfl
example : readPages 50 0 (fun _ => none) = (50, none) := rfl

end Scout.Slack.Pagination

namespace Scout.Slack.Envelope

-- project returns some value for every occurrence of the selected key,
-- including JSON null. Only a different key maps to none.
def observe (project : β → Option α) (prior : Option α) (fields : List β) : Option α :=
  fields.foldl (fun last field => (project field).or last) prior

theorem last_key_wins (project : β → Option α) (prior : Option α) (fields : List β) :
    observe project prior fields = (fields.reverse.findSome? project).or prior := by
  induction fields generalizing prior with
  | nil => simp [observe]
  | cons field fields ih =>
    change observe project ((project field).or prior) fields = _
    rw [ih, List.reverse_cons, List.findSome?_append]
    cases fields.reverse.findSome? project <;> cases h : project field <;> simp [List.findSome?, h, Option.or]

end Scout.Slack.Envelope

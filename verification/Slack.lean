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

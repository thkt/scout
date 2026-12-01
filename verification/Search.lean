import Std

namespace Scout.Search

inductive Provider where
  | brave | parallel
  deriving DecidableEq

-- Availability at Scout::search_client, including an already initialized
-- client. A failed credential lookup is distinct from a successful lookup
-- returning no usable key. The consulted list need not entail keychain I/O.
inductive Key where
  | available | missing | failed
  deriving DecidableEq

inductive Choice where
  | ready (provider : Provider)
  | missing (provider : Provider)
  | failed (provider : Provider)
  | bothMissing
  deriving DecidableEq

def chooseOne (p : Provider) : Key → Choice
  | .available => .ready p
  | .missing => .missing p
  | .failed => .failed p

def resolve (requested : Option Provider) (parallel brave : Key) : List Provider × Choice :=
  match requested with
  | some .brave => ([.brave], chooseOne .brave brave)
  | some .parallel => ([.parallel], chooseOne .parallel parallel)
  | none => match parallel with
    | .missing =>
      ([.parallel, .brave], if brave == .missing then .bothMissing else chooseOne .brave brave)
    | _ => ([.parallel], chooseOne .parallel parallel)

theorem fallback_iff (requested parallel brave) :
    (resolve requested parallel brave).1 = [.parallel, .brave] ↔
      requested = none ∧ parallel = .missing := by
  cases requested with
  | none => cases parallel <;> cases brave <;> decide
  | some p => cases p <;> cases parallel <;> cases brave <;> decide

theorem explicit_only (p parallel brave) :
    resolve (some p) parallel brave =
      ([p], chooseOne p (if p == .brave then brave else parallel)) := by
  cases p <;> rfl

theorem both_missing_iff (requested parallel brave) :
    (resolve requested parallel brave).2 = .bothMissing ↔
      requested = none ∧ parallel = .missing ∧ brave = .missing := by
  cases requested with
  | none => cases parallel <;> cases brave <;> decide
  | some p => cases p <;> cases parallel <;> cases brave <;> decide

-- The command's timeout label starts unset. Only a selected client changes it;
-- lookup errors, retries and all page results leave it alone. Tokio's choice
-- of a winning timeout or completed future is an input, not a timing proof.
inductive Event where
  | selected (p : Provider)
  | providerAttempt | providerResponse | pageResult

def labelStep (label : Option Provider) : Event → Option Provider
  | .selected p => some p
  | _ => label

theorem work_preserves_label (label : Option Provider) (events : List Event)
    (work : ∀ p, Event.selected p ∉ events) : events.foldl labelStep label = label := by
  induction events with
  | nil => rfl
  | cons e rest ih =>
    have tail : ∀ p, Event.selected p ∉ rest := fun p h => work p (by simp [h])
    cases e with
    | selected p => exact False.elim (work p (by simp))
    | _ => exact ih tail

-- Even a requested provider can be absent from a timeout label while its key
-- lookup is pending. Once selected, every later attempt keeps that provider.
example : resolve (some .brave) .available .available = ([.brave], .ready .brave) ∧
    ([] : List Event).foldl labelStep none = none ∧
    [Event.selected .brave, .providerAttempt, .pageResult].foldl labelStep none = some .brave := by
  decide

end Scout.Search

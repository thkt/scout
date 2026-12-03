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

-- A rank identifies an occurrence in the selected prefix, even for equal URLs.
-- A completion writes its own rank. Its outcome includes both page errors and timeouts.
def fillSlots (outcome : Fin n → α) (slots : Fin n → Option α) :
    List (Fin n) → Fin n → Option α
  | [] => slots
  | i :: rest => fillSlots outcome (fun j => if j = i then some (outcome i) else slots j) rest

theorem slot_after_completions (outcome : Fin n → α) (slots : Fin n → Option α)
    (order : List (Fin n)) (j : Fin n) :
    fillSlots outcome slots order j = if j ∈ order then some (outcome j) else slots j := by
  induction order generalizing slots with
  | nil => simp [fillSlots]
  | cons i rest ih =>
    rw [fillSlots, ih]
    by_cases h : j ∈ rest <;> by_cases e : j = i <;> simp_all

theorem all_slots_ready (outcome : Fin n → α) (order : List (Fin n))
    (completed : ∀ j, j ∈ order) (j : Fin n) :
    fillSlots outcome (fun _ => none) order j = some (outcome j) := by
  simp [slot_after_completions, completed]

end Scout.Search

import Std

namespace Scout.Search

inductive Provider where
  | brave | parallel
  deriving DecidableEq

-- Availability during search provider selection, including an already initialized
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

theorem ordered_lookup (requested parallel brave) :
    (resolve requested parallel brave).2 =
      let key := fun p => if p == Provider.brave then brave else parallel
      let candidates := requested.elim [.parallel, .brave] List.singleton
      match candidates.find? (fun p => key p != .missing) with
      | some p => chooseOne p (key p)
      | none => requested.elim .bothMissing Choice.missing := by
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

-- Only eligible Cloud URLs discard their decoded hl parameters. The host and
-- remaining hl values therefore determine the old eligibility bit.
theorem locale_key_tag (cloud recognized : Bool) (locales : List String) :
    let eligible := cloud && (locales.isEmpty || recognized)
    (cloud && (if eligible then [] else locales).isEmpty) = eligible := by
  cases cloud <;> cases locales <;> cases recognized <;> rfl

-- For one normalized Cloud-docs key (default English, explicit English, or Japanese),
-- the first row fixes the rank. Only a Japanese row leaves that slot open.
def preferEnglish (current : Bool × α) : List (Bool × α) → Bool × α
  | [] => current
  | row :: rest => if current.1 then current else
      preferEnglish (if row.1 then row else current) rest

theorem first_english_at_original_rank (current : Bool × α) (rows : List (Bool × α)) :
    preferEnglish current rows = ((current :: rows).find? Prod.fst).getD current := by
  induction rows generalizing current with
  | nil => cases current with | mk en _ => cases en <;> rfl
  | cons row rows ih =>
    obtain ⟨en, payload⟩ := current
    obtain ⟨nextEn, nextPayload⟩ := row
    cases en <;> cases nextEn <;> simp [preferEnglish, List.find?, ih]

theorem candidate_group_enabled (eligible : α → Bool) (members : List α) (prior : Bool) :
    members.foldl (fun seen row => seen || eligible row) prior = (prior || members.any eligible) := by
  induction members generalizing prior with
  | nil => simp
  | cons row rest ih => simp [ih, Bool.or_assoc]

theorem canonical_agreement (http : α → Prop) (first : α) (rest : List (Option α)) :
    (http first ∧ ∀ u ∈ rest, u = some first) ↔
      ∀ u ∈ some first :: rest, ∃ target, u = some target ∧ http target ∧ target = first := by
  simp
  grind

def destinationMatches (slugOnly currentDirect priorDirect : Bool) :=
  !slugOnly || currentDirect || priorDirect

-- Fix a candidate group and a final URL. Each retained row at this URL records
-- whether its original URL was the final URL. An absent key has no such rows.
theorem shared_destination (prior : List Bool) (slugOnly direct : Bool) :
    (!prior.isEmpty && (!slugOnly || direct || prior.any id)) =
      prior.any (destinationMatches slugOnly direct) := by
  cases slugOnly <;> cases direct <;> cases prior <;> simp [destinationMatches] <;> rfl

-- A retained row cannot change a previous destination flag. If either row was
-- direct, the shared destination would already have rejected the new row.
theorem retained_destination_keeps_first (prior : Option Bool) (slugOnly direct : Bool)
    (kept : prior.any (destinationMatches slugOnly direct) = false) :
    (prior.getD false || direct) = prior.getD direct := by
  cases prior with
  | none => simp
  | some p => cases slugOnly <;> cases direct <;> cases p <;> simp_all [destinationMatches]

-- Three same-slug sources share a destination and have no canonical links.
-- Two redirects can each match the direct source without matching each other.
theorem slug_match_nontransitive : let same := destinationMatches true
    same false true ∧ same true false ∧ ¬ same false false := by decide

-- Each accepted URL costs its UTF-8 length and one newline in the refill objective.
def appendUrlBytes (cap used url : Nat) :=
  if used + url < cap then used + 1 + url else used

theorem refill_objective_bounded (urls : List Nat) (cap used : Nat) (fits : used ≤ cap) :
    used ≤ urls.foldl (appendUrlBytes cap) used ∧ urls.foldl (appendUrlBytes cap) used ≤ cap := by
  apply urls.foldlRecOn (motive := fun n => used ≤ n ∧ n ≤ cap) _ ⟨Nat.le_refl _, fits⟩
  intro n bounds url _
  unfold appendUrlBytes
  split <;> omega

example : [100, 2].foldl (appendUrlBytes 10) 7 = 10 := by decide

-- Success decoding in BraveClient can move inside the retry loop. Observe
-- both the last request index and its result, for any provider response stream.
def runAttempts (again : ε → Bool) (response : Nat → Except ε α)
    (i : Nat) : Nat → Nat × Except ε α
  | 0 => (i, response i)
  | n + 1 => match response i with
    | .ok a => (i, .ok a)
    | .error e => if again e then runAttempts again response (i + 1) n else (i, .error e)

theorem map_attempt_success (again : ε → Bool) (response : Nat → Except ε α)
    (f : α → β) (i n : Nat) :
    runAttempts again (fun j => (response j).map f) i n =
      ((runAttempts again response i n).1, (runAttempts again response i n).2.map f) := by
  induction n generalizing i with
  | zero => rfl
  | succ n ih =>
    cases h : response i with
    | ok a => simp [runAttempts, h, Except.map]
    | error e =>
      cases decision : again e <;> simp [runAttempts, h, decision, Except.map]
      exact ih (i + 1)

theorem single_refill (again : ε → Bool) (response : Nat → Except ε α) :
    runAttempts again response 0 0 = (0, response 0) := rfl

end Scout.Search

namespace Scout.Search.PageNotes

inductive Reason where
  | raw | uncertain
  deriving DecidableEq, BEq

structure Page where
  url : String
  raw : Bool
  uncertain : Bool

def applies (p : Page) : Reason → Bool
  | .raw => p.raw
  | .uncertain => p.uncertain

def records (p : Page) := [Reason.raw, Reason.uncertain].filter (applies p)

theorem page_order (p : Page) :
    records p = (if p.raw then [.raw] else []) ++ (if p.uncertain then [.uncertain] else []) := by
  obtain ⟨url, raw, uncertain⟩ := p
  cases raw <;> cases uncertain <;> rfl

-- Looking up a predicate directly must give the same URL list as first
-- constructing each page's records and looking for the current reason.
theorem same_group (pages : List Page) (reason : Reason) :
    (pages.filter (fun p => applies p reason)).map Page.url =
      (pages.filter (fun p => (records p).contains reason)).map Page.url := by
  have membership (p : Page) : applies p reason = (records p).contains reason := by
    obtain ⟨url, raw, uncertain⟩ := p
    cases raw <;> cases uncertain <;> cases reason <;> rfl
  simp only [membership]

-- Each reason contributes one note if its matching URL group has a head.
-- Failed fetches precede these notes. A search failure has its own warning.
theorem provider_prefix (searchFailed : Bool) (failed : List α) (groups : List (List β)) :
    (!searchFailed && !(failed.isEmpty && (groups.filter (fun g => !g.isEmpty)).isEmpty)) =
      (!searchFailed && (!failed.isEmpty || groups.any (fun g => g.head?.isSome))) := by
  induction groups with
  | nil => cases searchFailed <;> cases failed <;> rfl
  | cons g gs ih =>
    cases g <;> simp_all

end Scout.Search.PageNotes

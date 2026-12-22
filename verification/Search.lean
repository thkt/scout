import Std

namespace Scout.Search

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
-- remaining hl values therefore determine eligibility.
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

end Scout.Search

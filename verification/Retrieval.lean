import Std

namespace Scout.Retrieval

structure Candidate where
  url : String
  pdf : Bool
  version : Option String

def add (seen : List Candidate) (row : Candidate) :=
  if row.url ∈ seen.map Candidate.url then seen else seen ++ [row]

def bounded (cap : Nat) (seen : List Candidate) : List Candidate → List Candidate
  | [] => seen
  | x :: xs => if seen.length = cap then seen else bounded cap (add seen x) xs

theorem retained_prefix (seen xs : List Candidate) : seen <+: xs.foldl add seen := by
  induction xs generalizing seen with
  | nil => exact List.prefix_rfl
  | cons x xs ih =>
    refine List.IsPrefix.trans (l₂ := add seen x) ?_ (ih _)
    unfold add
    split
    · exact List.prefix_rfl
    · exact List.prefix_append ..

theorem early_stop (cap : Nat) (seen xs : List Candidate) (h : seen.length ≤ cap) :
    bounded cap seen xs = (xs.foldl add seen).take cap := by
  induction xs generalizing seen with
  | nil => exact (List.take_of_length_le h).symm
  | cons x xs ih =>
    rw [bounded]
    split
    · next full =>
      obtain ⟨rest, eq⟩ := retained_prefix seen (x :: xs)
      rw [← eq, List.take_append_of_le_length (Nat.le_of_eq full.symm), List.take_of_length_le h]
    · next room =>
      apply ih
      unfold add
      split <;> simp_all <;> omega

theorem unique_urls (cap : Nat) (seen xs : List Candidate) (h : (seen.map Candidate.url).Nodup) :
    ((bounded cap seen xs).map Candidate.url).Nodup := by
  induction xs generalizing seen with
  | nil => exact h
  | cons x xs ih =>
    rw [bounded]
    split
    · exact h
    · apply ih
      unfold add
      split
      · exact h
      · next fresh =>
        rw [List.map_append, List.nodup_append]
        simp only [List.map_singleton, List.mem_singleton]
        exact ⟨h, by simp, fun _ mem _ eq same => fresh (eq ▸ same ▸ mem)⟩

theorem three_candidates (xs : List Candidate) :
    (bounded 3 [] xs).length = min 3 (xs.foldl add []).length := by
  rw [early_stop 3 [] xs (by decide), List.length_take]

theorem first_usable (usable : Candidate → Bool) (xs : List Candidate) :
    (bounded 3 [] xs).find? usable = ((xs.foldl add []).take 3).find? usable := by
  rw [early_stop 3 [] xs (by decide)]

inductive Original where
  | gone | denied | wallOrNotice | readable | otherError
  deriving DecidableEq

inductive Copy where
  | archive | openAccess
  deriving DecidableEq

def old (first : Original) (wayback doi : Bool) (archive oa : Option α) :
    Original ⊕ (Copy × α) :=
  match first with
  | .gone => if wayback then archive.elim (.inl .gone) (fun a => .inr (.archive, a)) else .inl first
  | .denied => if doi then oa.elim (.inl .denied) (fun a => .inr (.openAccess, a)) else .inl first
  | .wallOrNotice => if doi then oa.elim (.inl first) (fun a => .inr (.openAccess, a)) else .inl first
  | _ => .inl first

def route (first : Original) (wayback doi : Bool) : Option Copy :=
  match first with
  | .gone => if wayback then some .archive else none
  | .denied | .wallOrNotice => if doi then some .openAccess else none
  | _ => none

def choose (first : Original) (wayback doi : Bool) (archive oa : Option α) :
    Original ⊕ (Copy × α) :=
  let copy := (route first wayback doi).bind fun kind =>
    (match kind with | .archive => archive | .openAccess => oa).map (kind, ·)
  copy.elim (.inl first) Sum.inr

theorem fallback_equivalent (first wayback doi) (archive oa : Option α) :
    choose first wayback doi archive oa = old first wayback doi archive oa := by
  cases first <;> cases wayback <;> cases doi <;> cases archive <;> cases oa <;> rfl

theorem no_copy_preserves_original (first wayback doi) :
    choose (α := α) first wayback doi none none = .inl first := by
  cases first <;> cases wayback <;> cases doi <;> rfl

inductive Completion (α : Type) where
  | lookupHit | finished (outcome : α) | cancelled

def finish (timeout : α) (events : List α) (enabled : Bool) (c : Completion α) :=
  if enabled then
    let started := events ++ [timeout]
    match c with
    | .lookupHit => started.dropLast
    | .finished value => started.dropLast ++ [value]
    | .cancelled => started
  else events

theorem history (timeout : α) (events : List α) (enabled : Bool) (c : Completion α) :
    finish timeout events enabled c = events ++
      (if enabled then match c with
        | .lookupHit => []
        | .finished value => [value]
        | .cancelled => [timeout]
       else []) := by
  cases enabled <;> cases c <;> simp [finish]

theorem redundant_phrase (short long : List Char) (h : short <:+: long) (text : List Char) :
    (short <:+: text ∨ long <:+: text) ↔ short <:+: text :=
  ⟨fun hit => hit.elim id h.trans, Or.inl⟩

theorem javascript_phrase :
    "enable javascript".toList <:+: "enable javascript and cookies to continue".toList :=
  ⟨[], " and cookies to continue".toList, by decide⟩

theorem bot_phrase :
    "you're not a bot".toList <:+: "making sure you're not a bot".toList :=
  ⟨"making sure ".toList, [], by decide⟩

theorem cached_doi (normalize : String → String) (current prior : Option String) :
    current.any (fun d => some (normalize d) == prior) =
      ((current.map normalize).isSome && current.map normalize == prior) := by
  cases current <;> rfl

theorem truncation_flag (shift : α → List UInt8) (page : α) (budget : Nat) :
    let content := shift page
    (budget < content.length) ↔ (content.take budget).length < (shift page).length := by
  simp; omega

theorem first_version_kept (seen : List Candidate) (first : Candidate)
    (xs : List Candidate) (fresh : first.url ∉ seen.map Candidate.url)
    (room : seen.length < 3) :
    (bounded 3 seen (first :: xs))[seen.length]? = some first := by
  rw [early_stop _ _ _ (by omega), List.foldl_cons, add, ite_eq_right fresh]
  obtain ⟨tail, eq⟩ := retained_prefix (seen ++ [first]) xs
  rw [← eq, List.getElem?_take, ite_eq_left room, List.append_assoc]
  simp

theorem landing_and_pdf (pdf landing : Option String) (version : Option String) :
    (pdf.map (fun url => Candidate.mk url true version)).toList ++
      (landing.map (fun url => Candidate.mk url false version)).toList =
    [(pdf, true), (landing, false)].filterMap
      (fun row => row.1.map (fun url => Candidate.mk url row.2 version)) := by
  cases pdf <;> cases landing <;> rfl

inductive CandidateOutcome where
  | contentMismatch | accessWall | redirectNotice | emptyContent | selected
  deriving DecidableEq

def candidateOutcome (requiresPdf pdf wall notice empty : Bool) : CandidateOutcome :=
  if requiresPdf && !pdf then .contentMismatch
  else if wall then .accessWall
  else if notice then .redirectNotice
  else if empty then .emptyContent
  else .selected

theorem page_eligibility (requiresPdf pdf wall notice empty : Bool) :
    candidateOutcome requiresPdf pdf wall notice empty = .selected ↔
      (requiresPdf = true → pdf = true) ∧ wall = false ∧ notice = false ∧ empty = false := by
  cases requiresPdf <;> cases pdf <;> cases wall <;> cases notice <;> cases empty <;> decide

theorem candidate_history (requiresPdf pdf wall notice empty : Bool)
    (readable : pdf = true → empty = false) :
    candidateOutcome requiresPdf pdf wall notice empty =
      candidateOutcome requiresPdf pdf wall notice (!requiresPdf && empty) := by
  cases requiresPdf <;> cases pdf <;> cases empty <;> simp_all [candidateOutcome]

theorem pdf_range (first last count : Nat) (positive : 1 ≤ first) (ordered : first ≤ last)
    (boundedLast : last ≤ 2147483647) :
    1 ≤ last - first + 1 ∧ last - first + 1 ≤ 2147483647 ∧
      (count < last - first + 1 ↔ first + count ≤ last) := by omega

theorem page_number (first i : Nat) (positive : 1 ≤ first)
    (limit : first ≤ 2147483647) (indexed : i < 4096) :
    i + 1 + (first - 1) = i + first ∧ i + first < 4294967296 := by omega

theorem citation_slice (header body : List UInt8) (start stop : Nat)
    (ordered : start ≤ stop) (inside : stop ≤ body.length) :
    header.length + start ≤ header.length + stop ∧
    header.length + stop ≤ (header ++ body).length ∧
    ((header ++ body).drop (header.length + start)).take (stop - start) =
      (body.drop start).take (stop - start) := by
  rw [← List.drop_drop, List.drop_left]
  simp [ordered, inside]

theorem citation_cap (locations : List α) :
    (locations.take 4096).length ≤ 4096 ∧
    ((locations.drop 4096).isEmpty = false ↔ 4096 < locations.length) := by
  simp
  omega

theorem content_range (first last size : Nat) (ordered : first ≤ last)
    (valid : last < size) (limit : size < 2^64) :
    last + 1 < 2^64 ∧ (first > 0 ∨ last + 1 < size ↔ last - first + 1 < size) := by omega

theorem overlap_threshold (a b shared : Nat) (valid : shared ≤ a + b) :
    (10 * shared ≥ 9 * (a + b - shared)) ↔ 19 * shared ≥ 9 * a + 9 * b := by omega

end Scout.Retrieval

import Std

/- Run with lean +leanprover/lean4:v4.36.0 verification/Contracts.lean.
   The models describe local Rust decisions. Parsers, I/O and runtime scheduling
   supply their inputs. -/
namespace Scout

-- markdown::line_bounded_prefix: the UTF-8 prefix ends at floor; lfEnd is
-- one past the last LF in that prefix, or floor when there is none.
-- floor_char_boundary and ASCII LF make both positions valid UTF-8 boundaries.
def cut (length budget lfEnd : Nat) := if length ≤ budget then length else lfEnd

-- truncate_slack_output returns early when the source fits, so both of its
-- calls to line_bounded_prefix use budgets strictly smaller than the source.
theorem slack_cut_agrees (n budget lfEnd : Nat) (h : budget < n) :
    cut n budget lfEnd = lfEnd := by simp [cut, Nat.not_le_of_lt h]

theorem cut_bound (n budget floor lfEnd : Nat)
    (hf : floor ≤ budget) (hl : lfEnd ≤ floor) : cut n budget lfEnd ≤ budget := by
  unfold cut
  split <;> omega

-- A numeric bound alone would also admit returning zero for every truncated
-- nonempty input. Which prefix survives depends on the LF and UTF-8 positions.

-- Each nonterminal pass in truncate_slack_output has a dangling opener strictly
-- before endPos: the reported line already contains the opening markers.
-- This assumes the parser offsets identify that fence in the source prefix.
-- Its width fits in the source string, so width + 2 fits usize; Nat subtraction models saturating_sub.
theorem slack_cut_decreases (budget endPos start width reduced : Nat)
    (he : endPos ≤ budget) (hs : start < endPos)
    (noRoom : budget - endPos < width + 2)
    (hr : reduced ≤ budget - (width + 2)) :
    max start reduced < endPos := by omega

-- The body budget includes LF, ASCII markers and LF. The truncation note is appended afterwards.
theorem slack_closed_body_fits (budget endPos width : Nat)
    (he : endPos ≤ budget) (fits : width + 2 ≤ budget - endPos) :
    endPos + 1 + width + 1 ≤ budget := by omega

-- XHTML scanner: none is an ignored/skipped candidate, some n means an edit
-- ends at positive byte offset n+1. The old Option<String> tracks any edit.
def copiedThrough (initial : Nat) : List (Option Nat) → Nat
  | [] => initial
  | e :: rest => copiedThrough (e.elim initial (· + 1)) rest

theorem xhtml_owned_iff (events : List (Option Nat)) (initial : Nat) :
    copiedThrough initial events ≠ 0 ↔ initial ≠ 0 ∨ ∃ k, some k ∈ events := by
  induction events generalizing initial with
  | nil => simp [copiedThrough]
  | cons e rest ih => cases e <;> simp [copiedThrough, ih]

-- A byte-wise search visits exactly the prefix skipped by str::find('<').
def firstLt : List UInt8 → Option Nat
  | [] => none
  | b :: rest => if b == 60 then some 0 else (firstLt rest).map (· + 1)

theorem first_lt_after_prefix (pre tail : List UInt8) (clear : 60 ∉ pre) :
    firstLt (pre ++ 60 :: tail) = some pre.length := by
  induction pre with
  | nil => simp [firstLt]
  | cons b bs ih =>
    have hb : b ≠ 60 := fun h => clear (by simp [h])
    have hbs : 60 ∉ bs := fun h => clear (List.mem_cons_of_mem _ h)
    simp [firstLt, hb, ih hbs]

theorem first_lt_absent (bytes : List UInt8) : firstLt bytes = none ↔ 60 ∉ bytes := by
  induction bytes with
  | nil => simp [firstLt]
  | cons b rest ih =>
    by_cases h : b = 60
    · simp [h, firstLt]
    · simp [firstLt, h, Ne.symm h, ih]

-- pos + skipped identifies an ASCII '<'. For an ordinary recognized tag, the
-- closing-tag search resumes at or beyond the byte following the start tag.
-- Cursor positions are UTF-8 boundaries: start, EOF, or on either side of an ASCII delimiter.
theorem xhtml_cursor_progress (pos skipped next size : Nat)
    (found : pos + skipped < size) (advanced : pos + skipped + 1 ≤ next) (bound : next ≤ size) :
    next ≤ size ∧ size - next < size - pos := by omega

-- Classification::from_reqwest follows a finite Error::source chain. Each
-- element records whether the cause downcasts to std::io::Error.
def ioCause : List Bool → Bool
  | [] => false
  | head :: tail => if head then true else ioCause tail

theorem decode_io_iff (causes : List Bool) : ioCause causes = true ↔ true ∈ causes := by
  induction causes with
  | nil => simp [ioCause]
  | cons c cs ih => cases c <;> simp [ioCause, ih]

inductive NetworkKind | timeout | temporary | unknown deriving DecidableEq

def networkKind (timeout connect decode io : Bool) : NetworkKind :=
  if timeout then .timeout else if connect then .temporary else if decode && io then .temporary else .unknown

-- Both expressions use the same observations of the reqwest error, including repeated timeout checks.
theorem network_classification_agrees (timeout connect decode io : Bool) :
    (if timeout then NetworkKind.timeout else if connect || timeout || (decode && io)
      then .temporary else .unknown) =
    networkKind timeout connect decode io := by
  cases timeout <;> cases connect <;> cases decode <;> cases io <;> decide

-- Exit-code contract for a transport failure: timeouts take priority; a
-- connection failure or interrupted decode is temporary; the residual class
-- is unknown. ioCause inspects the finite error chain, including nested causes.
theorem transport_exit_contract (timeout connect decode : Bool) (causes : List Bool) :
    let kind := networkKind timeout connect decode (ioCause causes)
    (kind = .timeout ↔ timeout = true) ∧
    (kind = .temporary ↔ timeout = false ∧ (connect = true ∨ decode = true ∧ true ∈ causes)) ∧
    (kind = .unknown ↔ timeout = false ∧ connect = false ∧ (decode = false ∨ true ∉ causes)) := by
  have h := decode_io_iff causes
  cases timeout <;> cases connect <;> cases decode <;> cases e : ioCause causes <;>
    simp_all [networkKind]

-- retry_with_rate_limit: count attempts assuming the operation and any intervening sleep complete.
def attempts (again : Nat → Bool) : Nat → Nat
  | 0 => 1
  | n + 1 => if again n then 1 + attempts again n else 1

theorem retry_budget (again : Nat → Bool) (n : Nat) :
    1 ≤ attempts again n ∧ attempts again n ≤ n + 1 := by
  induction n with
  | zero => simp [attempts]
  | succ n ih => simp only [attempts]; split <;> omega

-- Request i (zero based) occurs exactly when it is within budget and every
-- earlier attempt permitted another request. The model indexes again by the
-- remaining retry slots after spending one. External cancellation is excluded.
theorem retry_reaches (again : Nat → Bool) (budget i : Nat) :
    i < attempts again budget ↔
      i ≤ budget ∧ ∀ j < i, again (budget - 1 - j) = true := by
  induction budget generalizing i with
  | zero => simp [attempts]; omega
  | succ n ih =>
    cases i with
    | zero => have := (retry_budget again (n+1)).1; simp; omega
    | succ i =>
      constructor
      · intro h
        have enabled : again n = true := by
          cases h' : again n <;> simp_all [attempts] <;> omega
        simp [attempts, enabled] at h
        obtain ⟨bound, earlier⟩ := (ih i).mp (by omega)
        refine ⟨by omega, ?_⟩
        intro j hj
        cases j with
        | zero => simpa using enabled
        | succ k => simpa [Nat.sub_sub, Nat.add_comm] using earlier k (by omega)
      · rintro ⟨bound, earlier⟩
        have enabled := earlier 0 (by omega)
        simp at enabled
        have tail : i < attempts again n := (ih i).mpr ⟨by omega, fun j hj => by
          simpa [Nat.sub_sub, Nat.add_comm] using earlier (j+1) (by omega)⟩
        simp [attempts, enabled]; omega

-- Fetcher::page: the second rendering site is enabled only when the first was skipped.
def browserSites (early raw thin : Bool) :=
  early.toNat + (!early && !raw && thin).toNat

theorem at_most_one_render (early raw thin : Bool) : browserSites early raw thin ≤ 1 := by
  cases early <;> cases raw <;> cases thin <;> decide

-- fetch_pages collects one outcome per attempted source before sorting by its unique
-- input index. The list models a completed collection, including failed fetches.
theorem research_accounts_for_each (outcomes : List Bool) :
    (outcomes.filter id).length + (outcomes.filter (! ·)).length = outcomes.length := by
  induction outcomes with
  | nil => rfl
  | cons b rest ih => cases b <;> simp_all <;> omega

-- Scout::research after the selected search client is available. fetch_pages returns a
-- report even if individual pages fail. The model concerns completed awaits.
theorem research_dispatch (lookup : Except ε α) (pages : α → β)
    (degradable : ε → Bool) (failed : ε → β) :
    (match lookup.map pages with
     | .ok report => Except.ok report
     | .error e => if degradable e then .ok (failed e) else .error e) =
    (match lookup with
     | .ok sources => .ok (pages sources)
     | .error e => if degradable e then .ok (failed e) else .error e) := by
  cases lookup <;> rfl

-- Each Rust push appends to the two wire arrays. A consumer reading index i
-- must get the message AND reason for the same original event, in emission order.
inductive NotePushes {α β : Type} : List (α × β) → List α → List β → Prop
  | empty : NotePushes [] [] []
  | push : NotePushes events notes reasons →
      NotePushes (events ++ [(note, reason)]) (notes ++ [note]) (reasons ++ [reason])

theorem notes_and_reasons {events : List (α × β)} {notes reasons}
    (h : NotePushes events notes reasons) :
    notes = events.map Prod.fst ∧ reasons = events.map Prod.snd := by
  induction h with
  | empty => simp
  | push _ ih => simp [ih.1, ih.2]

-- repo-read: convert a valid inclusive 1-based range to a half-open slice.
theorem repo_slice (start stop total : Nat) (hs : 1 ≤ start)
    (hin : start ≤ total) (ordered : start ≤ stop) :
    start - 1 < min stop total ∧ min stop total ≤ total := by omega

-- apply_line_range uses str::lines() for xs, start.saturating_sub(1) for skip,
-- and the line count for an omitted stop. Beyond EOF it emits a separate diagnostic.
theorem repo_window (xs : List α) (skip stop : Nat) :
    (xs.take stop).drop skip = xs.extract skip (max skip (min stop xs.length)) := by
  simp only [List.drop_take, List.extract_eq_take_drop, List.take_eq_take_iff, List.length_drop]
  omega

theorem repo_window_count (xs : List α) (skip stop : Nat) :
    ((xs.take stop).drop skip).length = min stop xs.length - skip := by simp

-- CLI --lines uses inclusive 1-based line numbers. For a valid starting
-- line, each output position identifies the original line, including repeated
-- or empty lines. xs[i]? is none past EOF; EOF diagnostics are a separate path.
theorem repo_line_at (xs : List α) (start stop offset : Nat) (positive : 0 < start) :
    ((xs.take stop).drop (start-1))[offset]? =
      (if start + offset ≤ stop then xs[start + offset - 1]? else none) := by
  rw [List.getElem?_drop, List.getElem?_take]
  by_cases h : start + offset ≤ stop
  · rw [ite_eq_left (by omega), ite_eq_left h, show start - 1 + offset = start + offset - 1 by omega]
  · simp [h, show ¬ start - 1 + offset < stop by omega]

-- parse_repo: both splitn(3, '/') and split('/') expose the same first two
-- fields, including empty ones. Neither parser inspects the remaining fields.
def repoFields (input : String) : List String :=
  let bare := ((input.dropPrefix? "https://github.com/").orElse
    (fun _ => input.dropPrefix? "http://github.com/")).getD input.toSlice
  ((bare.dropEndWhile '/').dropSuffix ".git").toString.splitOn "/"

def repoName (s : String) : Bool :=
  !s.isEmpty && s != "." && s != ".." &&
    s.toList.all (fun c => c.isAlphanum || ['-', '_', '.'].contains c)

def repoSlug (fields : List String) : Option (String × String) :=
  let owner := fields[0]?.getD ""
  let name := fields[1]?.getD ""
  if repoName owner && repoName name then some (owner, name) else none

theorem repo_slug_contract (fields : List String) (owner name : String) :
    repoSlug fields = some (owner, name) ↔
      (∃ tail, fields = owner :: name :: tail) ∧ repoName owner ∧ repoName name := by
  cases fields with
  | nil => simp [repoSlug, repoName]
  | cons first rest =>
    cases rest with
    | nil => simp [repoSlug, repoName]
    | cons second tail =>
      simp [repoSlug]
      grind

-- A GitHub repository identifier shown to a user should be reusable as the
-- positional argument identifying that same repository.
def reusableRepoDisplay (input : String) : Prop :=
  ∀ owner name, repoSlug (repoFields input) = some (owner, name) →
    repoSlug (repoFields (owner ++ "/" ++ name)) = some (owner, name)

theorem repo_display_counterexample : ¬ reusableRepoDisplay "o/r.git.git" := by
  intro reusable
  have parsed : repoSlug (repoFields "o/r.git.git") = some ("o", "r.git") := by cbv
  have next := reusable "o" "r.git" parsed
  have different : repoSlug (repoFields "o/r.git") = some ("o", "r") := by cbv
  change repoSlug (repoFields "o/r.git") = some ("o", "r.git") at next
  rw [different] at next
  contradiction

inductive RepoDecodePath | hint | bom | guess deriving DecidableEq

-- Results abstract the actual decoder calls, including binary rejection in
-- the guess path. encoding_rs supplies canonical names and identifies UTF-8.
def decodePath (hint bom : Bool) : RepoDecodePath :=
  if hint then .hint else if bom then .bom else .guess

def labeledDecode {ε enc text : Type} [DecidableEq enc] (utf8 : enc)
    (hint bom : Bool) (result : RepoDecodePath → Except ε (enc × text)) :
    Except ε (Option enc × text) :=
  let declared := fun (p : enc × text) => (some p.1, p.2)
  if hint then (result .hint).map declared
  else if bom then (result .bom).map declared
  else (result .guess).map fun (e, t) => (if e = utf8 then none else some e, t)

-- The previous caller projected (source, encoding, text) to the displayed
-- label and text. This equality also preserves the exact selected error.
theorem repo_decode_agrees {ε enc text : Type} [DecidableEq enc] (utf8 : enc)
    (label : enc → String) (canonical : ∀ e, label e = "utf-8" ↔ e = utf8)
    (hint bom : Bool) (result : RepoDecodePath → Except ε (enc × text)) :
    (labeledDecode utf8 hint bom result).map (fun (e, t) => (e.map label, t)) =
      (result (decodePath hint bom)).map (fun (e, t) =>
        (if decodePath hint bom = .guess ∧ label e = "utf-8" then none else some (label e), t)) := by
  cases hint <;> cases bom <;> simp [labeledDecode, decodePath, canonical]
  · cases result .guess with
    | error => rfl
    | ok p => by_cases h : p.1 = utf8 <;> simp [Except.map, h]
  · cases result .bom <;> rfl
  all_goals cases result .hint <;> rfl

theorem repo_label_absent_iff {ε enc text : Type} [DecidableEq enc] (utf8 : enc)
    (hint bom : Bool) (result : RepoDecodePath → Except ε (enc × text)) (t : text) :
    labeledDecode utf8 hint bom result = .ok (none, t) ↔
      hint = false ∧ bom = false ∧ result .guess = .ok (utf8, t) := by
  cases hint <;> cases bom <;> simp [labeledDecode]
  · cases result .guess with
    | error => simp [Except.map]
    | ok p => obtain ⟨e, body⟩ := p; by_cases h : e = utf8 <;> simp [Except.map, h]
  · cases result .bom <;> simp [Except.map]
  all_goals cases result .hint <;> simp [Except.map]

-- A tree entry survives only when it satisfies every selected filter.
def treeKeep (blob path glob : Bool) := blob && path && glob
theorem tree_filters (b p g : Bool) : treeKeep b p g = true ↔
    b = true ∧ p = true ∧ g = true := by cases b <;> cases p <;> cases g <;> decide

-- A user can track occurrences, including duplicates: every eligible input
-- occurs once at its original rank among eligible inputs, and nothing else occurs.
inductive Selection (p : α → Bool) : List α → List α → Prop
  | empty : Selection p [] []
  | keep : p x = true → Selection p xs ys → Selection p (x :: xs) (x :: ys)
  | skip : p x = false → Selection p xs ys → Selection p (x :: xs) ys

theorem filter_selection (xs : List α) (p : α → Bool) : Selection p xs (xs.filter p) := by
  induction xs with
  | nil => exact .empty
  | cons x xs ih =>
    cases h : p x <;> simp [h]
    · exact .skip h ih
    · exact .keep h ih

-- The path and glob predicates describe the matchers' answers for each entry.
theorem tree_selection (xs : List α) (blob path glob : α → Bool) :
    Selection (fun x => blob x && path x && glob x) xs (((xs.filter blob).filter path).filter glob) := by
  simpa [Bool.and_comm, Bool.and_left_comm, Bool.and_assoc] using
    filter_selection xs (fun x => blob x && path x && glob x)

-- research: sources paired with completed outcomes in input-rank order.
-- Only the top depth are attempted. Repeated sources retain their occurrences.
theorem research_selection (sources : List α) (depth : Nat) (ok : α → Bool) :
    let attempted := sources.take depth
    Selection ok attempted (attempted.filter ok) ∧
      Selection (! ok ·) attempted (attempted.filter (! ok ·)) :=
  ⟨filter_selection .., filter_selection ..⟩

-- repo-overview: ordered (section, result) observations for the list queries.
-- A failed section contributes its own reason even if a different section succeeded.
def sectionReasons : List (α × Bool) → List α
  | [] => []
  | (reason, succeeded) :: tail =>
    if succeeded then sectionReasons tail else reason :: sectionReasons tail

theorem failed_sections (sections : List (α × Bool)) :
    ∃ failed, Selection (fun item => !item.2) sections failed ∧
      sectionReasons sections = failed.map Prod.fst := by
  refine ⟨_, filter_selection .., ?_⟩
  induction sections with
  | nil => rfl
  | cons pair tail ih => obtain ⟨r, b⟩ := pair; cases b <;> simp [sectionReasons, ih]

-- read_rest_capped counts bytes held in the accumulator after the initial head check.
-- Allocator capacity and the chunk supplied by reqwest are outside this bound.
def acceptChunk (cap used chunk : Nat) : Option Nat :=
  if used + chunk > cap then none else some (used + chunk)
theorem accepted_chunk_bounded {cap used chunk next : Nat}
    (h : acceptChunk cap used chunk = some next) : next ≤ cap := by
  unfold acceptChunk at h
  split at h <;> simp_all

-- A checked head makes subtraction exact. The guard tests the chunk before copying it.
theorem chunk_room (cap used chunk : Nat) (bounded : used ≤ cap) :
    chunk ≤ cap - used ↔ used + chunk ≤ cap := by omega

-- fetch --output promises the original bytes up to the download limit.
-- The transport here reaches EOF without error. The initial head and declared
-- length have passed their own guards. Empty chunks and any chunking are allowed.
def readChunks (cap : Nat) (body : List UInt8) : List (List UInt8) → Option (List UInt8)
  | [] => some body
  | chunk :: rest => if chunk.length > cap - body.length then none
      else readChunks cap (body ++ chunk) rest

theorem complete_body_or_reject (cap : Nat) (head : List UInt8) (chunks : List (List UInt8))
    (initial : head.length ≤ cap) :
    readChunks cap head chunks =
      (let bytes := head ++ chunks.flatten
       if bytes.length ≤ cap then some bytes else none) := by
  induction chunks generalizing head with
  | nil => simp [readChunks, initial]
  | cons chunk rest ih =>
    simp only [readChunks, List.flatten_cons, List.length_append]
    split
    · split <;> first | omega | rfl
    · rename_i room
      rw [ih (head ++ chunk) (by simp; omega)]
      simp [List.append_assoc]

-- read_body_snippet applies this step before lossy UTF-8 decoding. Termination
-- additionally needs EOF, a read error, or enough bytes to reach the cap.
theorem snippet_prefix (body chunk : List α) (cap : Nat) (bounded : body.length ≤ cap) :
    body ++ chunk.take (cap - body.length) = (body ++ chunk).take cap := by
  rw [List.take_append, List.take_of_length_le bounded]

-- A post-copy check can reject an oversized accumulator. UTF-8 loss replacement
-- can also expand a one-byte diagnostic (U+FFFD is three bytes).
example : 3 + 2 > 4 ∧ acceptChunk 4 3 2 = none := by decide
example : '�'.utf8Size > 1 := by decide

-- Bounded page iteration: MoreWithoutCursor terminates even on the last page.
inductive PageAction | done | missing | cap | next deriving DecidableEq
def replyPage (more cursor last : Bool) :=
  if !more then PageAction.done else if !cursor then .missing else if last then .cap else .next
theorem page_continues_iff (m c l : Bool) :
    replyPage m c l = .next ↔ m = true ∧ c = true ∧ l = false := by
  cases m <;> cases c <;> cases l <;> decide

-- A single stdin buffer can be consumed at most once across any number of args.
def stdinUses (available : Bool) : List Bool → Nat
  | [] => 0
  | wants :: rest => if wants then (if available then 1 + stdinUses false rest else 0) else stdinUses available rest
theorem stdin_bound (a : Bool) (xs : List Bool) : stdinUses a xs ≤ a.toNat := by
  induction xs generalizing a with
  | nil => simp [stdinUses]
  | cons w rest ih =>
    have h := ih false
    have k := ih true
    cases w <;> cases a <;> simp_all [stdinUses]

-- Old watch::Sender::send stores nothing at zero receivers. send_replace stores
-- the new value for any receiver count. No transition resets it during a run.
def signalState (replace : Bool) (receivers : Nat) (old : Bool) :=
  if replace || receivers != 0 then true else old

example : signalState false 0 false = false := rfl
theorem sticky_interrupt (receivers : Nat) (old : Bool) :
    signalState true receivers old = true := by simp [signalState]

-- Each event supplies the line offset and the open state after track_fence.
def savedOpener (opened : Bool) (saved : Option Nat) : List (Nat × Bool) → Option Nat
  | [] => saved
  | (pos, after) :: rest =>
    let next := match opened, after with
      | false, true => some pos
      | true, false => none
      | _, _ => saved
    savedOpener after next rest

def candidateOpener (opened : Bool) (pos : Nat) : List (Nat × Bool) → Option Nat
  | [] => if opened then some pos else none
  | (offset, after) :: rest => candidateOpener after (if opened then pos else offset) rest

theorem candidate_opener_agrees (events : List (Nat × Bool)) (opened : Bool) (pos : Nat) :
    candidateOpener opened pos events =
      savedOpener opened (if opened then some pos else none) events := by
  induction events generalizing opened pos with
  | nil => rfl
  | cons item rest ih =>
    obtain ⟨offset, after⟩ := item
    cases opened <;> cases after <;> simp [candidateOpener, savedOpener, ih]

-- A returned offset comes from a real line opener, assuming any incoming open
-- state already held a valid offset. In conservative_dangling_start, the scan
-- starts closed; each offset is zero or follows an ASCII LF.
theorem candidate_opener_valid (valid : Nat → Prop) (events : List (Nat × Bool))
    (lines : ∀ e ∈ events, valid e.1) (opened : Bool) (pos : Nat)
    (initial : opened = true → valid pos) (k : Nat)
    (result : candidateOpener opened pos events = some k) : valid k := by
  induction events generalizing opened pos with
  | nil => cases opened <;> simp_all [candidateOpener]
  | cons e rest ih =>
    obtain ⟨offset, after⟩ := e
    apply ih (fun e h => lines e (List.mem_cons_of_mem _ h)) after
      (if opened then pos else offset) _ result
    intro _
    cases opened
    · exact lines (offset, after) (by simp)
    · exact initial rfl

-- finish_report_body takes independent offsets from track_fence and the Markdown
-- parser. Four-space indentation can make only the conservative scan see an opener.
def rewriteStart (fetched : Bool) (conservative actual : Option Nat) :=
  ((conservative.map (fun start => if fetched then start else 0)).toList ++ actual.toList).min?

theorem rewrite_start_cases (fetched : Bool) (c a : Option Nat) :
    rewriteStart fetched c a = (match c, a with
      | some i, some j => some (if fetched then min i j else 0)
      | some i, none => some (if fetched then i else 0)
      | none, a => a) := by
  cases fetched <;> cases c <;> cases a <;> simp [rewriteStart, List.min?]

-- Each line is either copied or has a recognized three-byte marker and a
-- suffix whose bytes are kept or discarded. LF separator counts are unchanged.
inductive YamlLineSize where
  | literal (bytes : Nat)
  | marker (suffixBytes : Nat) (keepSuffix : Bool)

def YamlLineSize.bytes (rewritten : Bool) : YamlLineSize → Nat
  | .literal n => n
  | .marker n keep => 3 + (if rewritten && !keep then 0 else n)

theorem yaml_suffix_fits (lines : List YamlLineSize) :
    (lines.map (YamlLineSize.bytes true)).sum ≤ (lines.map (YamlLineSize.bytes false)).sum := by
  induction lines with
  | nil => simp
  | cons line rest ih =>
    cases line with
    | literal n => simpa [YamlLineSize.bytes] using ih
    | marker n keep => cases keep <;> simp_all [YamlLineSize.bytes] <;> omega

-- markdown::closes_fence. indent counts leading ASCII spaces; run is the
-- remainder after removing trailing space, tab and CR. Markers are ASCII, so
-- for an all-marker run its character count equals Rust's byte length.
def closesFence (indent width : Nat) (marker : UInt8) (run : List UInt8) : Bool :=
  decide (indent ≤ 3 ∧ width ≤ run.length) && run.all (· == marker)

theorem closes_fence_iff (indent width : Nat) (marker : UInt8) (run : List UInt8) :
    closesFence indent width marker run = true ↔
      indent ≤ 3 ∧ ∃ extra, run = List.replicate (width + extra) marker := by
  simp only [closesFence, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true,
    beq_iff_eq]
  constructor
  · rintro ⟨⟨hi, hw⟩, hall⟩
    exact ⟨hi, run.length - width, List.eq_replicate_iff.mpr ⟨by omega, hall⟩⟩
  · rintro ⟨hi, extra, rfl⟩
    exact ⟨⟨hi, by simp⟩, fun _ h => List.eq_of_mem_replicate h⟩

-- shift_headings appends markdown[copied..start] after the edits already
-- emitted. For each byte in this gap, locate that same byte in the final
-- output, even when earlier edits changed its offset. Rust copies original
-- Markdown using ordered heading offsets from report_parser_input: its CR/LF
-- and tab/space substitutions preserve byte widths and UTF-8 boundaries.
-- The first gap includes frontmatter. Code-block bytes are protected when
-- the parser places them outside every edited heading range.
theorem heading_gap_preserved (source emitted later : List UInt8) (copied start i : Nat)
    (lo : copied ≤ i) (hi : i < start) (bound : start ≤ source.length) :
    (emitted ++ ((source.drop copied).take (start - copied) ++ later))[emitted.length + (i - copied)]? = source[i]? := by
  rw [List.getElem?_append_right (by omega)]
  simp only [Nat.add_sub_cancel_left]
  rw [List.getElem?_append_left (by simp only [List.length_take, List.length_drop]; omega),
      List.getElem?_take_of_lt (by omega), List.getElem?_drop]
  congr 1
  omega

-- A fence of width max(2,longest)+1 exceeds every backtick run of the body.
theorem fence_wider (longest run : Nat) (h : run ≤ longest) :
    run < max 2 longest + 1 ∧ 3 ≤ max 2 longest + 1 := by omega

-- GitHubClient::file_body selects one logical blob lookup. Its HTTP request can retry.
def needsBlob (inlineSize : Option Nat) := inlineSize.getD 0 == 0
theorem blob_request_iff (size : Option Nat) :
    needsBlob size = true ↔ size = none ∨ size = some 0 := by
  cases size <;> simp [needsBlob]

-- After filtering, search preserves result order and duplicates. A missing Brave web object yields no results.
def searchResults (web : Option (List α)) : List α := web.getD []
-- The Markdown payload before stdout framing is a newline join of URL bytes.
-- Upstream JSON accepts arbitrary strings; LF-free rows are a real assumption.
theorem search_lines_roundtrip (urls : List (List UInt8)) (nonempty : urls ≠ [])
    (clean : ∀ url ∈ urls, 10 ∉ url) :
    (([10] : List UInt8).intercalate (searchResults (some urls))).splitOn 10 = urls :=
  List.splitOn_intercalate 10 clean nonempty
example : searchResults (α := Nat) none = searchResults (some []) := rfl

-- normalization is one input character to one output character. The byte
-- widths also agree, so every following source offset remains usable. The forward
-- loop in normalize_lone_cr reads the next byte before it has been changed.
def normalizeCR (c : Char) (next : Option Char) : Char :=
  if c = '\r' ∧ next ≠ some '\n' then '\n' else c

theorem cr_width (c : Char) (next : Option Char) :
    (normalizeCR c next).utf8Size = c.utf8Size := by
  unfold normalizeCR
  split
  · rename_i h
    rw [h.1]
    decide
  · rfl

theorem remaining_cr (c : Char) (next : Option Char) :
    normalizeCR c next = '\r' ↔ c = '\r' ∧ next = some '\n' := by
  by_cases hc : c = '\r' <;> by_cases hn : next = some '\n' <;> simp [normalizeCR, hc, hn]

def normalizedChars : List Char → List Char
  | [] => []
  | c :: cs => normalizeCR c cs.head? :: normalizedChars cs

theorem prefix_offsets_preserved (chars : List Char) (k : Nat) :
    ((normalizedChars chars).take k).map Char.utf8Size =
    (chars.take k).map Char.utf8Size := by
  induction chars generalizing k with
  | nil => simp [normalizedChars]
  | cons c cs ih =>
    cases k <;> simp [normalizedChars, cr_width, ih]

-- A slice that already fits can end with a partial line. This witness explains
-- why reusing the Slack cut rule elsewhere needs the truncation precondition.
example : cut 3 3 2 ≠ 2 := by decide

-- tools::typo: each admitted DP computation spends its full rectangular
-- interior. A rejected computation exits before touching the matrix.
def remainingCells : Nat → List Nat → Option Nat
  | left, [] => some left
  | left, cost :: rest =>
    if cost ≤ left then remainingCells (left - cost) rest else none

theorem dp_budget {left after : Nat} (costs : List Nat)
    (ok : remainingCells left costs = some after) : costs.sum + after = left := by
  induction costs generalizing left with
  | nil => simp_all [remainingCells]
  | cons c cs ih =>
    simp only [remainingCells] at ok
    split at ok
    · have tail := ih ok
      simp only [List.sum_cons]
      omega
    · contradiction

-- osa_distance_chars seeds row zero with column indices. Row one skips the
-- transposition branch. Thereafter each cell reads the two previous rows and
-- the already-written cell to its left. This proof assumes the step recurrence.
-- short_path_scores_match_non_overlapping_edit_scripts separately exercises
-- the Rust distance against an edit-script oracle on bounded input.
def rollingRows {α : Type} (step : Nat → α → α → α) (first second : α) : Nat → α × α
  | 0 => (first, second)
  | n + 1 =>
    let (older, previous) := rollingRows step first second n
    (previous, step n older previous)

theorem osa_rows_agree {α : Type} (row : Nat → α) (step : Nat → α → α → α)
    (recurrence : ∀ n, step n (row n) (row (n+1)) = row (n+2)) (n : Nat) :
    rollingRows step (row 0) (row 1) n = (row n, row (n+1)) := by
  induction n with
  | zero => rfl
  | succ n ih => simp [rollingRows, ih, recurrence]

-- Lifecycle observations from a connected CDP session. Other messages do
-- not add a load. Eligibility to read the DOM requires a load from this very
-- navigation, with both IDs on the same event (not on separate events).
structure LifecycleEvent where
  name : String
  frame : Nat
  loader : Nat

def observedLoads (events : List LifecycleEvent) :=
  (events.filter (fun e => e.name == "load")).map (fun e => (e.frame, e.loader))

theorem loader_matches (events : List LifecycleEvent) (frame loader : Nat) :
    (observedLoads events).contains (frame, loader) = true ↔
      ∃ e ∈ events, e.name = "load" ∧ e.frame = frame ∧ e.loader = loader := by
  simp [observedLoads]
  grind

-- Proxy dial allocation never divides by zero and never schedules more than
-- the remaining duration. Units here are ticks of the same duration.
theorem dial_budget (count i remaining minimum : Nat) (hi : i < count) :
    0 < count - i ∧ min (max (remaining / (count - i)) minimum) remaining ≤ remaining := by
  constructor
  · omega
  · exact Nat.min_le_right ..

-- fetch --output, at the create_new call. Model one path with no external
-- writer. create_new refuses an existing path; write_all success stores every
-- input byte. The OS can reject creation, writing, syncing, or cleanup.
def saveFile (prior : Option (List UInt8)) (body partialFile : List UInt8)
    (canCreate written synced removed : Bool) : Bool × Option (List UInt8) :=
  if prior.isSome || !canCreate then (false, prior)
  else if written && synced then (true, some body)
  else (false, if removed then none else some (if written then body else partialFile))

theorem existing_file_preserved (old body partialFile : List UInt8) (c w s r : Bool) :
    saveFile (some old) body partialFile c w s r = (false, some old) := by simp [saveFile]

theorem saved_verbatim_iff (prior : Option (List UInt8)) (body partialFile bytes : List UInt8)
    (c w s r : Bool) :
    saveFile prior body partialFile c w s r = (true, some bytes) ↔
      prior = none ∧ c ∧ w ∧ s ∧ body = bytes := by
  cases prior <;> cases c <;> cases w <;> cases s <;> simp [saveFile]

-- A failed cleanup can leave a partial file. A failed save therefore does not
-- promise an absent path, even when the path was initially absent.
example : saveFile none [1, 2] [1] true false false false = (false, some [1]) := rfl

-- Numeric proof uses the disjoint first octets of the four raster signatures.
-- GIF's two versions share the same format tag.
def imageFirst (fmt : Fin 4) : Nat := [0x89, 0xff, 0x47, 0x52][fmt.val]!
theorem unique_image_prefix : ∀ a b : Fin 4, imageFirst a = imageFirst b → a = b := by decide

-- A paused request arriving at capacity waits for one pending check before
-- inserting its own. No other branch can push a pending check.
theorem pending_checks (n cap : Nat) (positive : 0 < cap) (bounded : n ≤ cap) :
    (if n = cap then n - 1 else n) + 1 ≤ cap ∧ (n = cap → 0 < n) := by
  split <;> omega

-- GitHub reset and HTTP-date Retry-After use the same saturating difference.
theorem expired_hint (target now : Nat) : target - now = 0 ↔ target ≤ now := by omega

end Scout

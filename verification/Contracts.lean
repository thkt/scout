import Std

/- Run with lean +leanprover/lean4:v4.36.0 verification/Contracts.lean.
   The models describe local Rust decisions. Parsers, I/O and runtime scheduling
   supply their inputs. -/
namespace Scout

-- markdown::line_bounded_prefix: the UTF-8 prefix ends at floor; lineEnd is
-- one past the last complete LF, CR or CRLF, or floor when there is none.
-- floor_char_boundary and the ASCII line endings give valid UTF-8 boundaries.
def cut (length budget lineEnd : Nat) := if length ≤ budget then length else lineEnd

-- truncate_slack_output returns early when the source fits, so both of its
-- calls to line_bounded_prefix use budgets strictly smaller than the source.
theorem slack_cut_agrees (n budget lineEnd : Nat) (h : budget < n) :
    cut n budget lineEnd = lineEnd := by simp [cut, Nat.not_le_of_lt h]

theorem cut_bound (n budget floor lineEnd : Nat)
    (hf : floor ≤ budget) (hl : lineEnd ≤ floor) : cut n budget lineEnd ≤ budget := by
  unfold cut
  split <;> omega

-- A numeric bound alone would also admit returning zero for every truncated
-- nonempty input. Which prefix survives depends on the complete line endings and UTF-8 positions.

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

-- The parser saw a nonempty opening fence, so the retained prefix cannot
-- be empty. Both fee comparisons then admit exactly the same prefix.
theorem slack_prefix_budget (budget endPos start width : Nat)
    (bounded : endPos ≤ budget) (opened : start < endPos) :
    endPos ≤ budget - (width + 2) ↔ width + 2 ≤ budget - endPos := by omega

-- Without the opener precondition, saturating subtraction would admit an
-- empty prefix even when the closing marker itself cannot fit.
example : 0 ≤ 1 - (3 + 2 : Nat) ∧ ¬ (3 + 2 ≤ 1 - (0 : Nat)) := by decide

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
  induction pre <;> simp_all [firstLt, ne_comm]

theorem first_lt_absent (bytes : List UInt8) : firstLt bytes = none ↔ 60 ∉ bytes := by
  induction bytes using firstLt.induct <;> simp_all [firstLt, ne_comm]

-- pos + skipped identifies an ASCII '<'. For an ordinary recognized tag, the
-- closing-tag search resumes at or beyond the byte following the start tag.
-- Cursor positions are UTF-8 boundaries: start, EOF, or on either side of an ASCII delimiter.
theorem xhtml_cursor_progress (pos skipped next size : Nat)
    (found : pos + skipped < size) (advanced : pos + skipped + 1 ≤ next) (bound : next ≤ size) :
    next ≤ size ∧ size - next < size - pos := by omega

-- After recognizing a closing "</", the old scanner resumed its next
-- '<' search at '/'. Starting just beyond '/' reaches the same candidate.
theorem xhtml_after_closing_slash (tail : List UInt8) :
    firstLt (47 :: tail) = (firstLt tail).map (· + 1) := rfl

-- A delimited tag name identifies at most one member of the raw-text vocabulary.
-- Once the opener is known, testing that name agrees with searching all names.
theorem xhtml_known_closer (names : List α) (accepts : α → Bool) (tag : α)
    (known : tag ∈ names)
    (unique : ∀ a ∈ names, ∀ b ∈ names, accepts a → accepts b → a = b) :
    names.find? accepts = some tag ↔ accepts tag := by
  refine ⟨List.find?_some, fun hit => ?_⟩
  cases result : names.find? accepts with
  | none => exact absurd hit (List.find?_eq_none.mp result tag known)
  | some found =>
    rw [unique found (List.mem_of_find?_eq_some result) tag known (List.find?_some result) hit]

-- Classification::from_reqwest follows a finite Error::source chain. Each
-- element records whether the cause downcasts to std::io::Error.
def ioCause (causes : List Bool) := causes.any id

theorem decode_io_iff (causes : List Bool) : ioCause causes = true ↔ true ∈ causes := by
  simp [ioCause]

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

-- RetryPolicy::run: count attempts assuming the operation and any intervening sleep complete.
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
      rw [Nat.forall_lt_succ_left]
      cases enabled : again n
      · simp [attempts, enabled]
      · simpa [attempts, enabled, Nat.add_comm 1, Nat.sub_sub] using ih i

-- Given one or more retry slots, a rate-limited first response starts a second
-- request exactly when its Retry-After fits the scheduler's 300-second cap.
theorem retry_after_first_limit (slots : Nat) (hint : Option Nat) (later : Nat → Bool) :
    let again := fun i => if i = slots then hint.all (· ≤ 300) else later i
    1 < attempts again (slots + 1) ↔ ∀ s ∈ hint, s ≤ 300 := by
  cases hint <;> simp [retry_reaches]

-- Fetcher::page: the second rendering site is enabled only when the first was skipped.
def browserSites (early raw thin : Bool) :=
  early.toNat + (!early && !raw && thin).toNat

theorem at_most_one_render (early raw thin : Bool) : browserSites early raw thin ≤ 1 := by
  cases early <;> cases raw <;> cases thin <;> decide

-- fetch_pages fills one slot per attempted source. The list models a completed
-- collection in input order, including failed fetches.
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

theorem repo_readme_decode_agrees {ε enc text : Type} [DecidableEq enc] (utf8 : enc)
    (hint bom : Bool) (result : RepoDecodePath → Except ε (enc × text)) :
    (labeledDecode utf8 hint bom result).map Prod.snd =
      (result (decodePath hint bom)).map Prod.snd := by
  cases hint <;> cases bom <;> simp [labeledDecode, decodePath]
  · cases result .guess <;> rfl
  · cases result .bom <;> rfl
  all_goals cases result .hint <;> rfl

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

-- In-place Vec::retain visits entries in order with the combined predicate.
theorem tree_retain_agrees (xs : List α) (blob path glob : α → Bool) :
    xs.filter (fun x => blob x && path x && glob x) =
      (((xs.filter blob).filter path).filter glob) := by
  simp [Bool.and_comm, Bool.and_left_comm]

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

-- Joining by section fixes the output order even when the failures arrive in another order.
theorem overview_failure_order [DecidableEq α] (order arrivals reordered : List α)
    (same : arrivals.Perm reordered) :
    sectionReasons (order.map fun r => (r, !arrivals.contains r)) =
      order.filter (fun r => reordered.contains r) := by
  induction order with
  | nil => rfl
  | cons r rest ih =>
    have eq := same.contains_eq (a := r)
    cases h : arrivals.contains r <;> simp_all [sectionReasons]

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

-- Given clean EOF, changing chunk boundaries preserves size rejection and the
-- parser's complete result (including its own error on malformed JSON).
theorem capped_json_chunking (cap : Nat) (a b : List (List UInt8))
    (sameBytes : a.flatten = b.flatten) (parse : List UInt8 → Except ε α) :
    (readChunks cap [] a).map parse = (readChunks cap [] b).map parse := by
  simp only [complete_body_or_reject cap [] _ (Nat.zero_le _), List.nil_append, sameBytes]

-- read_body_snippet applies this step before lossy UTF-8 decoding. Termination
-- additionally needs EOF, a read error, or enough bytes to reach the cap.
theorem snippet_prefix (body chunk : List α) (cap : Nat) (bounded : body.length ≤ cap) :
    body ++ chunk.take (cap - body.length) = (body ++ chunk).take cap := by
  rw [List.take_append, List.take_of_length_le bounded]

-- eof distinguishes a clean end from a transport error after the last chunk.
def readSnippet (room : Nat) (eof : Bool) : List (List UInt8) → Option (List UInt8)
  | [] => if room = 0 ∨ eof then some [] else none
  | chunk :: rest => if room = 0 then some [] else
      (chunk.take room ++ ·) <$> readSnippet (room - chunk.length) eof rest

theorem snippet_before_transport_error (room : Nat) (eof : Bool) (chunks : List (List UInt8)) :
    readSnippet room eof chunks =
      if room ≤ chunks.flatten.length ∨ eof then some (chunks.flatten.take room) else none := by
  induction chunks generalizing room with
  | nil => simp [readSnippet]
  | cons chunk rest ih =>
    by_cases zero : room = 0
    · simp [zero, readSnippet]
    · have fits : room - chunk.length ≤ rest.flatten.length ↔
          room ≤ chunk.length + rest.flatten.length := by omega
      simp only [readSnippet, zero, ite_false, ih, fits, List.flatten_cons, List.length_append,
        List.take_append]
      split <;> rfl

-- A post-copy check can reject an oversized accumulator. UTF-8 loss replacement
-- can also expand a one-byte diagnostic (U+FFFD is three bytes).
example : readChunks 4 [1, 2, 3] [[4, 5]] = none := by decide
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
theorem stdin_uses_exact (a : Bool) (xs : List Bool) :
    stdinUses a xs = (a && xs.contains true).toNat := by
  induction xs generalizing a with
  | nil => cases a <;> rfl
  | cons w rest ih => cases a <;> cases w <;> simp [stdinUses, ih]
theorem stdin_bound (a : Bool) (xs : List Bool) : stdinUses a xs ≤ a.toNat := by
  rw [stdin_uses_exact]
  cases a <;> cases xs.contains true <;> decide
-- Resolving repository and path independently would offer the same buffer twice.
example : stdinUses true [true, true] = 1 ∧ stdinUses true [true] + stdinUses true [true] = 2 := by decide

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
-- starts closed; each offset is zero or follows an ASCII CR or LF.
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

-- Both providers discard empty URLs and filter CR/LF before search or research consumes the rows.
-- A missing Brave web object is modeled by none; Parallel supplies a list.
def cleanUrl (u : List UInt8) := !(u.isEmpty || u.contains 13 || u.contains 10)
def searchResults (web : Option (List (List UInt8))) := (web.getD []).filter cleanUrl

example : searchResults none = searchResults (some []) := rfl

theorem search_retains_in_order (web) :
    Selection cleanUrl (web.getD []) (searchResults web) := filter_selection _ _

private theorem retained_row {web url} (h : url ∈ searchResults web) : url ≠ [] ∧ 10 ∉ url := by
  have guard := (List.mem_filter.mp h).2
  simp [cleanUrl] at guard
  exact ⟨guard.1.1, guard.2⟩

theorem search_lines_roundtrip (web) (nonempty : searchResults web ≠ []) :
    (([10] : List UInt8).intercalate (searchResults web)).splitOn 10 = searchResults web := by
  apply List.splitOn_intercalate 10 _ nonempty
  exact fun _ h => (retained_row h).2

theorem retained_urls_nonempty (web) : [] ∉ searchResults web := fun h => (retained_row h).1 rfl

namespace Cli

-- Successful writes of all chunks, before interpreting an I/O failure.
def stdoutWrites (body : List UInt8) : List (List UInt8) :=
  match body.getLast? with
  | none => []
  | some last => if last = 10 then [body] else [body, [10]]

theorem stdout_framing_idempotent (body : List UInt8) :
    (stdoutWrites (stdoutWrites body).flatten).flatten = (stdoutWrites body).flatten := by
  cases h : body.getLast? with
  | none => simp [stdoutWrites, h]
  | some last =>
    by_cases newline : last = 10 <;> simp [stdoutWrites, h, newline]

end Cli

def stdoutBytes (payload : List UInt8) : List UInt8 := (Cli.stdoutWrites payload).flatten

-- The last retained URL is nonempty and LF-free, so its joined payload is
-- also nonempty and does not already end in LF.
private theorem joined_last (u : List UInt8) (tail : List (List UInt8))
    (clean : ∀ row ∈ u :: tail, row ≠ [] ∧ 10 ∉ row) :
    ∃ last, (([10] : List UInt8).intercalate (u :: tail)).getLast? = some last ∧ last ≠ 10 := by
  induction tail generalizing u with
  | nil =>
    have ⟨ne, noLF⟩ := clean u (by simp)
    refine ⟨u.getLast ne, ?_, ?_⟩
    · simp [List.getLast?_eq_some_getLast ne]
    · exact fun h => noLF (h ▸ List.getLast_mem ne)
  | cons v vs ih =>
    obtain ⟨x, last, ne⟩ := ih v (fun r hr => clean r (List.mem_cons_of_mem _ hr))
    refine ⟨x, ?_, ne⟩
    rw [List.intercalate_cons_cons, List.getLast?_append, last]
    rfl

-- Drop the final split field corresponding to the terminator. This also
-- decodes zero output bytes to zero rows.
theorem search_stdout_roundtrip (web) :
    ((stdoutBytes (([10] : List UInt8).intercalate (searchResults web))).splitOn 10).dropLast =
      searchResults web := by
  cases rows : searchResults web with
  | nil => rfl
  | cons u us =>
    obtain ⟨x, last, ne⟩ := joined_last u us fun _ h =>
      retained_row (web := web) (by rwa [rows])
    have split := search_lines_roundtrip web (by simp [rows])
    rw [rows] at split
    simp [stdoutBytes, Cli.stdoutWrites, last, ne, List.splitOn_append_cons_self, split]
    exact List.dropLast_concat (l₁ := u :: us) (b := [])

-- normalization is one input character to one output character. The byte
-- widths also agree, so every following source offset remains usable. Each replacement
-- uses an offset and a lookahead byte from the original string.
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

-- The reverse scan carries one bit: after spaces and tabs, the suffix begins
-- with CR, LF, or EOF. Its recurrence uses the unmodified source character.
def horizontal (c : Char) := c == ' ' || c == '\t'
def lineEnd (c : Char) := c == '\r' || c == '\n'
def trailingPadding (cs : List Char) := ((cs.dropWhile horizontal).head?).all lineEnd

theorem trailing_step (c : Char) (cs : List Char) :
    trailingPadding (c :: cs) = (lineEnd c || (trailingPadding cs && horizontal c)) := by
  by_cases h : horizontal c = true
  · have e : lineEnd c = false := by
      simp [horizontal] at h
      rcases h with rfl | rfl <;> decide
    simp [trailingPadding, List.dropWhile, h, e]
  · simp [trailingPadding, List.dropWhile, h]

def normalizedChars (tabs : Bool) : List Char → List Char
  | [] => []
  | c :: cs =>
    (if tabs && trailingPadding cs && c == '\t' then ' ' else normalizeCR c cs.head?) ::
      normalizedChars tabs cs

theorem prefix_offsets_preserved (chars : List Char) (k : Nat) (tabs : Bool := false) :
    ((normalizedChars tabs chars).take k).map Char.utf8Size =
    (chars.take k).map Char.utf8Size := by
  induction chars generalizing k with
  | nil => simp [normalizedChars]
  | cons c cs ih =>
    cases k with
    | zero => rfl
    | succ k =>
      simp only [normalizedChars, List.take_succ_cons, List.map_cons, ih]
      split <;> simp_all [cr_width] <;> decide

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

-- A paused request arriving at capacity waits for one pending check before
-- inserting its own. No other branch can push a pending check.
theorem pending_checks (n cap : Nat) (positive : 0 < cap) (bounded : n ≤ cap) :
    (if n = cap then n - 1 else n) + 1 ≤ cap ∧ (n = cap → 0 < n) := by
  split <;> omega

-- GitHub reset and HTTP-date Retry-After use the same saturating difference.
theorem expired_hint (target now : Nat) : target - now = 0 ↔ target ≤ now := by omega

-- is_thin_extract consumes Rust char values. Classify '<' and '>' first,
-- then use char::is_whitespace. This scanner has no HTML parser or entity state.
namespace ExtractText
inductive Symbol where
  | lt | gt | space | other
  deriving DecidableEq

-- Each entry gives (inside tag after this scalar, emit this scalar).
def step : Bool → Symbol → Bool × Bool
  | _, .lt => (true, false)
  | inside, .gt => (false, !inside)
  | inside, .space => (inside, false)
  | inside, .other => (inside, !inside)

def emitted (inside : Bool) : List Symbol → List Symbol
  | [] => []
  | x :: xs =>
    let (next, keep) := step inside x
    if keep then x :: emitted next xs else emitted next xs

-- Shared scanner with script/style suppression disabled. Byte offsets come
-- from the caller; only the presence of the latest opener matters here.
def sharedVisible (start : Option Nat) : List (Nat × Symbol) → List Symbol
  | [] => []
  | (offset, x) :: xs =>
    match x with
    | .lt => sharedVisible (some (offset + 1)) xs
    | .gt => if start.isSome then sharedVisible none xs else .gt :: sharedVisible none xs
    | _ => if start.isSome then sharedVisible start xs else x :: sharedVisible start xs

theorem shared_visible_extract (xs : List (Nat × Symbol)) (start : Option Nat) :
    (sharedVisible start xs).filter (· != .space) = emitted start.isSome (xs.map Prod.snd) := by
  induction xs generalizing start with
  | nil => rfl
  | cons head xs ih =>
    obtain ⟨offset, x⟩ := head
    cases start <;> cases x <;> simp [sharedVisible, emitted, step, ih]

-- Previous loop, with k+1 characters still needed. The counter advanced
-- only on the emitting branch and returned immediately at the threshold.
def oldThin (inside : Bool) (k : Nat) : List Symbol → Bool
  | [] => true
  | x :: xs =>
    let (next, keep) := step inside x
    if keep then
      match k with
      | 0 => false
      | k' + 1 => oldThin next k' xs
    else oldThin next k xs

-- nth(k).is_none() in the new scanner. For every suffix and initial scan
-- state it agrees with the early return, including at the exact threshold.
theorem nth_agrees (xs : List Symbol) (inside : Bool) (k : Nat) :
    oldThin inside k xs = ((emitted inside xs)[k]?).isNone := by
  induction xs generalizing inside k with
  | nil => simp [oldThin, emitted]
  | cons x xs ih =>
    cases inside <;> cases x <;> cases k <;> simp [oldThin, emitted, step, ih]

theorem thin_iff (rawFallback : Bool) (xs : List Symbol) :
    (rawFallback || ((emitted false xs)[49]?).isNone) = true ↔
      rawFallback = true ∨ (emitted false xs).length < 50 := by
  simp [Option.isNone_iff_eq_none, Nat.lt_succ_iff]

-- The ASCII tag delimiters alone cannot identify HTML-visible text.
-- This empty element is already non-thin. Its attribute contains the only
-- letters after the first '>'. Space is the only whitespace in this witness.
example :
    let html := "<i title=\" >" ++ String.ofList (List.replicate 50 'x') ++ "\"></i>"
    let xs := html.toList.map fun c => match c with
      | '<' => Symbol.lt | '>' => .gt | ' ' => .space | _ => .other
    oldThin false 49 xs = false := by decide

end ExtractText

-- Successful finite read_to_end through Read::take(cap+1), before UTF-8
-- validation and whitespace trimming. The oversized branch precedes decoding.
def stdinProbe (cap : Nat) (bytes : List UInt8) :=
  let probe := bytes.take (cap + 1)
  if probe.length > cap then none else some probe

theorem stdin_probe_exact (cap : Nat) (bytes : List UInt8) :
    stdinProbe cap bytes = (if bytes.length ≤ cap then some bytes else none) ∧
    (bytes.take (cap+1)).length ≤ cap+1 := by
  by_cases h : bytes.length ≤ cap
  · simp [stdinProbe, h, List.take_of_length_le (by omega : bytes.length ≤ cap+1)] <;> omega
  · simp [stdinProbe, h, Nat.min_eq_left (by omega : cap+1 ≤ bytes.length)]

-- Reference behavior of the former rank sort. A sorted permutation with
-- unique input ranks reproduces the original order, independent of stability.
theorem research_restores_order (expected actual : List (Nat × α))
    (same : actual.Perm expected)
    (sorted : actual.Pairwise (fun a b => a.1 ≤ b.1))
    (ranked : expected.Pairwise (fun a b => a.1 ≤ b.1))
    (unique : ∀ a ∈ expected, ∀ b ∈ expected, a.1 = b.1 → a = b) :
    actual = expected :=
  same.eq_of_pairwise (fun a b ha hb ab ba =>
    unique a (same.subset ha) b hb (Nat.le_antisymm ab ba)) sorted ranked

-- Slack conversations.replies, across all received pages. Missing timestamps
-- are kept on every occurrence; known timestamps identify the first payload.
def slackKeep (seen : List Nat) : List (Option Nat × α) → List (Option Nat × α)
  | [] => []
  | (none, v) :: xs => (none, v) :: slackKeep seen xs
  | (some t, v) :: xs =>
      if t ∈ seen then slackKeep seen xs else (some t, v) :: slackKeep (t :: seen) xs

-- Carrying the timestamp set across a page boundary preserves payload order.
def rememberTimestamp (seen : List Nat) (row : Option Nat × α) : List Nat :=
  match row.1 with
  | none => seen
  | some t => if t ∈ seen then seen else t :: seen

theorem slack_page_boundary (page rest : List (Option Nat × α)) (seen : List Nat) :
    slackKeep seen (page ++ rest) =
      slackKeep seen page ++ slackKeep (page.foldl rememberTimestamp seen) rest := by
  induction seen, page using slackKeep.induct <;>
    simp_all [slackKeep, rememberTimestamp]

theorem slack_first_payload (xs : List (Option Nat × α)) (t : Nat) (seen : List Nat) :
    (slackKeep seen xs).filter (fun x => x.1 == some t) =
      (if t ∈ seen then [] else (xs.filter (fun x => x.1 == some t)).take 1) := by
  induction seen, xs using slackKeep.induct with
  | case3 seen k v xs known ih | case4 seen k v xs known ih =>
    by_cases same : k = t <;> simp_all [slackKeep, Ne.symm] <;> assumption
  | _ => simp_all [slackKeep]

-- The authors-then-mentions scan uses the same seen.insert step, with
-- every ID present. Truncating its result cannot schedule a second lookup.
theorem slack_lookup_once (ids : List Nat) (id cap : Nat) :
    let selected := slackKeep [] (ids.map (fun k => (some k, ())))
    (((selected.take cap).filter (fun x => x.1 == some id)).length) ≤ 1 := by
  dsimp only
  apply Nat.le_trans ((List.take_sublist cap _).filter _).length_le
  rw [slack_first_payload]
  exact List.length_take_le 1 _

theorem slack_untimed (xs : List (Option Nat × α)) (seen : List Nat) :
    (slackKeep seen xs).filter (fun x => x.1.isNone) = xs.filter (fun x => x.1.isNone) := by
  induction seen, xs using slackKeep.induct <;> simp_all [slackKeep]

-- repo-overview asks for one mixed issues page, then drops pull requests.
-- True denotes an ordinary issue. Even five available issues need not appear.
theorem overview_first_page (rows : List Bool) (n : Nat) :
    ((rows.take n).filter id).length ≤ min n rows.length := by
  simpa using List.length_filter_le (p := id) (l := rows.take n)

example : let rows := List.replicate 5 false ++ List.replicate 5 true
          (rows.take 5).filter id = [] ∧ ((rows.filter id).take 5).length = 5 := by decide

-- A consumer that sees only the first n entries cannot reconstruct the
-- rest of a remote list. Keep all observed metadata fixed. This applies when
-- no independent length, continuation data, or later entries are available.
theorem unseen_suffix_ambiguous (page : List α) (extra : α) (recover : List α → List α) :
    ¬ (recover (page.take page.length) = page ∧
       recover ((page ++ [extra]).take page.length) = page ++ [extra]) := by
  simp only [List.take_length, List.take_left]
  rintro ⟨a, b⟩
  have impossible := congrArg List.length (a.symm.trans b)
  simp at impossible

-- repo-tree emits raw paths in its fenced block. Size-less entries append LF.
-- Two lists with the same file count and different paths can produce identical bytes.
def treePathRows (paths : List (List UInt8)) := paths.flatMap (· ++ [10])
theorem tree_rows_collision :
    treePathRows [[97,10,98],[99]] = treePathRows [[97],[98,10,99]] := by decide

-- RepoPath::parse rejects before get_contents. TreeEntry::path is a plain
-- string from the response and never passes through this positional parser.
def readablePath (path : String) : Bool :=
  let chars := path.toList
  !(chars.isEmpty || chars.head? == some '/' || chars.contains (Char.ofNat 0) ||
    chars.contains '\n' || chars.contains '\r' || (chars.splitOn '/').contains ['.', '.'])

theorem listed_path_unreadable : let path := "a\nb"
    treePathRows [path.toUTF8.data.toList] = [97,10,98,10] ∧ readablePath path = false := by decide

-- Successful candidate matching selects near blobs from the same path language
-- as repo-read, ranks them, and returns at most the requested prefix. An aborted
-- scan returns no candidates. Neither the score nor ties can admit a rejected path.
theorem suggested_path_readable (blobs : List String) (near : String → Bool)
    (le : String → String → Bool) (n : Nat) {path : String}
    (hint : path ∈ ((((blobs.filter readablePath).filter near).mergeSort le).take n)) :
    readablePath path = true := by
  have kept := List.mem_mergeSort.mp (List.mem_of_mem_take hint)
  exact (List.mem_filter.mp (List.mem_filter.mp kept).1).2

-- Generic MIME sniffing appends entire reqwest chunks until 12 bytes or EOF.
-- The later read_rest_capped receives the full head and the untouched tail.
def sniffHead (head : List UInt8) (chunks : List (List UInt8)) :
    List UInt8 × List (List UInt8) :=
  match chunks with
  | [] => (head, [])
  | next :: rest => if head.length < 12 then sniffHead (head ++ next) rest
                    else (head, next :: rest)

theorem sniff_conserves_bytes (head : List UInt8) (chunks : List (List UInt8)) :
    (sniffHead head chunks).1 ++ (sniffHead head chunks).2.flatten = head ++ chunks.flatten := by
  induction head, chunks using sniffHead.induct <;>
    simp [sniffHead, *, List.append_assoc]

theorem sniff_signature_prefix (head : List UInt8) (chunks : List (List UInt8)) :
    (sniffHead head chunks).1.take 12 = (head ++ chunks.flatten).take 12 := by
  induction head, chunks using sniffHead.induct with
  | case3 head chunk rest full =>
    simp [sniffHead, full, List.take_append, Nat.sub_eq_zero_of_le (Nat.le_of_not_gt full)]
  | _ => simp_all [sniffHead]

theorem sniff_overshoot (extra : Nat) :
    (sniffHead [] [List.replicate (12 + extra) 0]).1.length = 12 + extra := by
  simp [sniffHead]

-- decode_content: C2 A3 is valid under both explicit labels. Rust tests of
-- encoding_rs supply the two decoded strings. A byte-only selector cannot
-- always recover which of these texts the author intended.
theorem encoding_intent_ambiguous (decode : List UInt8 → String) :
    ¬ (decode [0xc2, 0xa3] = "£" ∧ decode [0xc2, 0xa3] = "Â£") := by
  rintro ⟨a, b⟩
  exact (by decide : "£" ≠ "Â£") (a.symm.trans b)

-- Connection::command on the success path. A matching reply can be stored
-- while work is pending. Other IDs and sessions cannot replace it. Receive,
-- process, a matching error and deserialization may independently fail.
structure CommandReply where
  id : Nat
  session : Option Nat
  value : Nat

def acceptReply (id : Nat) (session : Option Nat) (saved : Option Nat) (r : CommandReply) :=
  if r.id = id ∧ r.session = session then some r.value else saved

theorem unrelated_replies_preserve (id session saved) (rs : List CommandReply)
    (foreign : ∀ r ∈ rs, ¬ (r.id = id ∧ r.session = session)) :
    rs.foldl (acceptReply id session) saved = saved := by
  induction rs with
  | nil => rfl
  | cons r rs ih =>
    have miss := foreign r (by simp)
    simp only [List.foldl_cons, acceptReply, miss, ↓reduceIte]
    exact ih (fun q h => foreign q (by simp [h]))

def readyReply (saved : Option Nat) (checks interceptions : Nat) :=
  if interceptions = 0 ∧ checks = 0 then saved else none

theorem command_returns_iff (saved checks interceptions value) :
    readyReply saved checks interceptions = some value ↔
    saved = some value ∧ checks = 0 ∧ interceptions = 0 := by
  by_cases h : interceptions = 0 ∧ checks = 0 <;> simp_all [readyReply, and_comm]

theorem loopback_first_response_error (responses : List (Option ε)) (earlier : Option ε) :
    responses.foldl Option.or earlier = earlier.or (responses.findSome? id) := by
  induction responses generalizing earlier with
  | nil => cases earlier <;> rfl
  | cons response rest ih =>
    simp only [List.foldl_cons, ih]
    cases earlier <;> cases response <;> rfl

-- Secrets are abstract opaque values. Each entry is the result *after*
-- Redacted::new rejects missing/blank values and trims the rest. The fallback
-- decision here is its resulting value, not a claim the command was executed.
def firstSecret (fallback : Option α) (values : List (Option α)) :=
  (values.findSome? id).or fallback

theorem credential_precedence (blank : Nat) (value : α) (rest) (fallback) :
    firstSecret fallback (List.replicate blank none ++ some value :: rest) = some value := by
  induction blank <;> simp_all [List.replicate_succ, firstSecret]

theorem credentials_exhausted (blank : Nat) (fallback : Option α) :
    firstSecret fallback (List.replicate blank none) = fallback := by
  induction blank <;> simp_all [List.replicate_succ, firstSecret]

-- CommandOutput sets degraded from notes and omits the reasons field exactly
-- when empty. Compose both decisions with the separate append-only trace proof.
theorem degraded_wire_agrees {events : List (α × β)} {notes reasons}
    (h : NotePushes events notes reasons) :
    (!notes.isEmpty) = (!events.isEmpty) ∧ reasons.isEmpty = events.isEmpty := by
  obtain ⟨rfl, rfl⟩ := notes_and_reasons h
  cases events <;> simp

end Scout

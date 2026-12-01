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

-- Both expressions use the same observations of the reqwest error, including repeated timeout checks.
theorem network_classification_agrees (timeout connect decode io : Bool) :
    (if timeout then NetworkKind.timeout else if connect || timeout || (decode && io)
      then .temporary else .unknown) =
    (if timeout then .timeout else if connect then .temporary else if decode && io
      then .temporary else .unknown) := by
  cases timeout <;> cases connect <;> cases decode <;> cases io <;> decide

-- retry_with_rate_limit: count attempts assuming the operation and any intervening sleep complete.
def attempts (again : Nat → Bool) : Nat → Nat
  | 0 => 1
  | n + 1 => if again n then 1 + attempts again n else 1

theorem retry_budget (again : Nat → Bool) (n : Nat) :
    1 ≤ attempts again n ∧ attempts again n ≤ n + 1 := by
  induction n with
  | zero => simp [attempts]
  | succ n ih => simp only [attempts]; split <;> omega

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

-- Scout::research after the Brave client is available. fetch_pages returns a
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

-- Degradation starts with empty vectors. Each successful push grows both once.
inductive Counts : Nat → Nat → Prop
  | empty : Counts 0 0
  | push {a b} : Counts a b → Counts (a + 1) (b + 1)

theorem notes_and_reasons {a b} (h : Counts a b) : a = b := by
  induction h with
  | empty => rfl
  | push _ ih => omega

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

-- Stripping .git once from the whole input makes display followed by parsing
-- non-idempotent for some accepted names.
example : repoSlug (repoFields "o/r.git.git") = some ("o", "r.git") ∧
    repoSlug (repoFields "o/r.git") = some ("o", "r") := by
  cbv
  exact ⟨rfl, rfl⟩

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

-- Repeated stable filters preserve occurrence order, including equal entries.
theorem tree_order (xs : List α) (blob path glob : α → Bool) :
    List.Sublist (((xs.filter blob).filter path).filter glob) xs :=
  List.filter_sublist.trans (List.filter_sublist.trans List.filter_sublist)

-- Applies to the ranked outcomes after sorting and to section failures in processing order.
theorem outcome_order (xs : List α) (succeeded : α → Bool) :
    List.Sublist (xs.filter succeeded) xs ∧ List.Sublist (xs.filter (! succeeded ·)) xs :=
  ⟨List.filter_sublist, List.filter_sublist⟩

-- repo-overview: a list section records one note/reason for a failed query.
theorem failed_sections (flags : List Bool) :
    (flags.filter id).length ≤ flags.length := List.length_filter_le ..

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

-- A fence of width max(2,longest)+1 exceeds every backtick run of the body.
theorem fence_wider (longest run : Nat) (h : run ≤ longest) :
    run < max 2 longest + 1 ∧ 3 ≤ max 2 longest + 1 := by omega

-- GitHubClient::file_body selects one logical blob lookup. Its HTTP request can retry.
def needsBlob (inlineSize : Option Nat) := inlineSize.getD 0 == 0
theorem blob_request_iff (size : Option Nat) :
    needsBlob size = true ↔ size = none ∨ size = some 0 := by
  cases size <;> simp [needsBlob]

-- search returns the Brave list as-is, including its order and duplicates.
def searchResults (web : Option (List α)) : List α := web.getD []
theorem search_order (rows : List α) : searchResults (some rows) = rows := rfl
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
-- the already-written cell to its left, establishing the recurrence below.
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

-- Connection::navigate requires the matching frame AND loader before DOM read.
def loaded (events : List (Nat × Nat)) (frame loader : Nat) :=
  events.contains (frame, loader)
theorem loader_matches (events : List (Nat × Nat)) (frame loader : Nat) :
    loaded events frame loader = true ↔ (frame, loader) ∈ events := by simp [loaded]

-- Proxy dial allocation never divides by zero and never schedules more than
-- the remaining duration. Units here are ticks of the same duration.
theorem dial_budget (count i remaining minimum : Nat) (hi : i < count) :
    0 < count - i ∧ min (max (remaining / (count - i)) minimum) remaining ≤ remaining := by
  constructor
  · omega
  · exact Nat.min_le_right ..

-- write_all then sync_all: success requires both. Cleanup is a separate
-- fallible OS operation; a write failure plus failed unlink can leave a file.
def saveOK (created written synced : Bool) := created && written && synced
theorem save_success (c w s : Bool) : saveOK c w s = true ↔
    c = true ∧ w = true ∧ s = true := by cases c <;> cases w <;> cases s <;> decide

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

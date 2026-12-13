import Std

/- Run with lean +leanprover/lean4:v4.36.0 verification/Contracts.lean.
   The models describe local Rust decisions. Parsers, I/O and runtime scheduling
   supply their inputs. -/
namespace Scout

-- markdown::line_bounded_prefix: the UTF-8 prefix ends at floor; lineEnd is
-- one past the last complete LF, CR or CRLF, or floor when there is none.
-- floor_char_boundary and the ASCII line endings give valid UTF-8 boundaries.
def cut (length budget lineEnd : Nat) := if length ≤ budget then length else lineEnd

theorem cut_bound (n budget floor lineEnd : Nat)
    (hf : floor ≤ budget) (hl : lineEnd ≤ floor) : cut n budget lineEnd ≤ budget := by
  unfold cut
  split <;> omega

-- A numeric bound alone would also admit returning zero for every truncated
-- nonempty input. Which prefix survives depends on the complete line endings and UTF-8 positions.

-- XHTML scanner: none is an ignored/skipped candidate, some n means an edit
-- ends at positive byte offset n+1. A nonzero cursor records that an edit occurred.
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

-- Old watch::Sender::send stores nothing at zero receivers. send_replace stores
-- the new value for any receiver count. No transition resets it during a run.
def signalState (replace : Bool) (receivers : Nat) (old : Bool) :=
  if replace || receivers != 0 then true else old

example : signalState false 0 false = false := rfl
theorem sticky_interrupt (receivers : Nat) (old : Bool) :
    signalState true receivers old = true := by simp [signalState]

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

-- Both providers discard empty URLs and filter CR/LF before search consumes the rows.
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
-- why selecting the last complete line requires a truncation precondition.
example : cut 3 3 2 ≠ 2 := by decide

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

theorem expired_hint (target now : Nat) : target - now = 0 ↔ target ≤ now := by omega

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
  apply rs.foldlRecOn (motive := (· = saved)) _ rfl
  intro _ unchanged reply member
  simp [acceptReply, foreign reply member, unchanged]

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

theorem credential_reads (keys seen : List α) (read : α → Option β) :
    let lookup (key : α) : StateM (List α) (Option β) := fun trace => (read key, trace ++ [key])
    (keys.findSomeM? lookup).run seen =
      (keys.findSome? read, seen ++ keys.take (keys.findIdx (fun k => (read k).isSome) + 1)) := by
  induction keys generalizing seen with
  | nil => simp; rfl
  | cons k ks ih =>
    cases h : read k <;>
      simp [List.findSomeM?, List.findSome?, List.findIdx_cons, h, StateT.run, bind,
        StateT.bind, pure, StateT.pure]
    simpa [StateT.run, List.append_assoc] using ih (seen ++ [k])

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

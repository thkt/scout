import Std

namespace Scout.Markdown

-- The two writes in escape_text could only be enabled by disjoint characters.
-- Context (indentation, following text, or list position) can disable either.
theorem single_escape (c : Char) (leading syntaxEscape : Bool)
    (blockChar : leading = true → c ∈ ['=', '~', '>', '-', '+', '#'])
    (inlineChar : syntaxEscape = true → c ∈ ['&', '\\', '*', '_', '`', '[', ']', '<', '.']) :
    leading.toNat + syntaxEscape.toNat = (leading || syntaxEscape).toNat := by
  cases leading <;> cases syntaxEscape <;> try rfl
  have block := blockChar rfl
  have other := inlineChar rfl
  simp only [List.mem_cons, List.not_mem_nil, or_false] at block
  rcases block with h | h | h | h | h | h <;> subst c <;> simp at other

-- Scan backwards from the UTF-8 floor at the byte budget. Distances are byte
-- offsets from that floor; none selects the full available UTF-8 prefix.
def nearestDelimiter : List UInt8 → Option Nat
  | [] => none
  | b :: rest => if b = 10 ∨ b = 13 then some 0 else Nat.succ <$> nearestDelimiter rest

-- Reference scan checks the following source byte at every CR, including when
-- that byte lies beyond the available prefix.
def nearestComplete : List UInt8 → Option UInt8 → Option Nat
  | [], _ => none
  | b :: rest, next =>
    if b = 10 ∨ (b = 13 ∧ next ≠ some 10) then some 0
    else Nat.succ <$> nearestComplete rest (some b)

theorem scan_agrees_after_non_lf (rev : List UInt8) (next : Option UInt8)
    (notLF : next ≠ some 10) : nearestComplete rev next = nearestDelimiter rev := by
  induction rev generalizing next with
  | nil => rfl
  | cons b bs ih =>
    by_cases lf : b = 10 <;> by_cases cr : b = 13 <;>
      simp [nearestComplete, nearestDelimiter, lf, cr, notLF, ih]

-- Rust discards just the final CR of a split CRLF before searching for the
-- nearest CR or LF. Interior CRLF pairs require no lookahead in this search.
def cutDistance : List UInt8 → Option UInt8 → Option Nat
  | [], _ => none
  | b :: rest, next => if b = 13 ∧ next = some 10 then Nat.succ <$> nearestDelimiter rest
                       else nearestDelimiter (b :: rest)

theorem cut_prefers_complete (rev : List UInt8) (next : Option UInt8) :
    cutDistance rev next = nearestComplete rev next := by
  cases rev with
  | nil => rfl
  | cons b bs =>
    by_cases lf : b = 10 <;> by_cases cr : b = 13 <;> by_cases n : next = some 10 <;>
      simp [cutDistance, nearestComplete, nearestDelimiter, lf, cr, n, scan_agrees_after_non_lf]

-- A fetch note ends in LF. When the following partial line has no line
-- ending, the last complete line ends at the note for any UTF-8 floor.
theorem note_precedes_partial_line (fragment notes : List UInt8) (next : Option UInt8)
    (noEnding : ∀ b ∈ fragment, b ≠ 10 ∧ b ≠ 13) :
    nearestComplete (fragment ++ 10 :: notes) next = some fragment.length := by
  induction fragment generalizing next with
  | nil => simp [nearestComplete]
  | cons b rest ih =>
    obtain ⟨notLF, notCR⟩ := noEnding b (by simp)
    have restOk : ∀ c ∈ rest, c ≠ 10 ∧ c ≠ 13 := by
      intro c member
      exact noEnding c (by simp [member])
    simp [nearestComplete, notLF, notCR, ih _ restOk]

-- README reuses a final LF as the first newline before its byte-count note.
-- Fetch and Slack supply both LFs after their retained body.
theorem readme_note_separator (body note : List UInt8) :
    body ++ (if body.getLast? = some 10 then [10] else [10, 10]) ++ note =
      body ++ (10 :: 10 :: note).drop (if body.getLast? = some 10 then 1 else 0) := by
  split <;> simp_all

-- Unconditionally adding both LFs would change a README ending in CRLF.
example : ([13, 10] : List UInt8) ++ [10] ≠ [13, 10] ++ [10, 10] := by decide

-- Model the link formatter's explicit escape alphabet. The surrounding
-- CommonMark parser also recognizes other inline syntax; delimiter roundtrip
-- here makes no claim about arbitrary Markdown parsing.
def mark (inlineText reference : Bool) (b : UInt8) :=
  [92, 91, 93, 40, 41].contains b || (reference && b == 38) || (inlineText && (b == 124 || b == 60))

def foldLine (b : UInt8) : UInt8 := if b = 10 ∨ b = 13 then 32 else b

-- Tag each byte with the result of the reference lookahead. Decoding works
-- for any such tags, including when adjacent ampersands have different tags.
def escaped (inlineText : Bool) (item : UInt8 × Bool) :=
  if mark inlineText item.2 item.1 then [92, item.1] else [foldLine item.1]

def readEscapes : List UInt8 → List UInt8
  | 92 :: x :: rest => x :: readEscapes rest
  | x :: rest => x :: readEscapes rest
  | [] => []

theorem read_escaped (inlineText : Bool) (xs : List (UInt8 × Bool)) :
    readEscapes (xs.flatMap (escaped inlineText)) = xs.map (fun item => foldLine item.1) := by
  induction xs with
  | nil => rfl
  | cons item bs ih =>
    obtain ⟨b, reference⟩ := item
    by_cases h : mark inlineText reference b = true
    · have nlf : b ≠ 10 := by rintro rfl; cases inlineText <;> cases reference <;> simp [mark] at h
      have ncr : b ≠ 13 := by rintro rfl; cases inlineText <;> cases reference <;> simp [mark] at h
      simp [escaped, h, readEscapes, ih, foldLine, nlf, ncr]
    · have nback : b ≠ 92 := by rintro rfl; cases inlineText <;> cases reference <;> simp [mark] at h
      have single : foldLine b ≠ 92 := by unfold foldLine; split <;> simp_all
      simp [escaped, h, readEscapes, single, ih]

end Scout.Markdown

namespace Scout.Markdown.Events

inductive Event where
  | openBlock | openFence | endBlock | endHeading | hardBreak | text
  deriving DecidableEq

inductive Action where
  | inspectFence | shiftHeading
  deriving DecidableEq

-- The original consumers incremented depth on entry and decremented it on
-- exit. A hard break anywhere inside a root heading vetoes its rewrite.
def original (depth : Nat) (hard : Bool) : List Event → List Action
  | [] => []
  | .openBlock :: xs => original (depth+1) (depth != 0 && hard) xs
  | .openFence :: xs =>
    (if depth = 0 then [.inspectFence] else []) ++ original (depth+1) (depth != 0 && hard) xs
  | .endBlock :: xs => original (depth-1) hard xs
  | .endHeading :: xs =>
    (if depth-1 = 0 ∧ !hard then [.shiftHeading] else []) ++ original (depth-1) hard xs
  | .hardBreak :: xs => original depth true xs
  | .text :: xs => original depth hard xs

def opens (e : Event) := decide (e = .openBlock) || decide (e = .openFence)
def closes (e : Event) := decide (e = .endBlock) || decide (e = .endHeading)

def shared (depth : Nat) (hard : Bool) : List Event → List Action
  | [] => []
  | e :: xs =>
    let parent := depth - (closes e).toNat
    let actions := if parent = 0 ∧ e = .openFence then [.inspectFence]
                   else if parent = 0 ∧ e = .endHeading ∧ !hard then [.shiftHeading]
                   else []
    let nextHard := if opens e && parent == 0 then false else decide (e = .hardBreak) || hard
    actions ++ shared (parent + (opens e).toNat) nextHard xs

theorem same_actions (xs : List Event) (depth : Nat) (hard : Bool) :
    shared depth hard xs = original depth hard xs := by
  induction xs generalizing depth hard with
  | nil => rfl
  | cons e xs ih =>
    cases e <;> cases depth <;> cases hard <;> simp [shared, original, opens, closes, ih]

end Scout.Markdown.Events

namespace Scout.Markdown.Table

-- The widths come from nonempty rows of direct th/td children.
def widest (seen : Nat) : List Nat → Nat
  | [] => seen
  | w :: ws => widest (max seen w) ws

-- The former pass removed the chosen header and seeded the maximum with its
-- width. The sizing pass now scans the original rows before promoting it.
theorem header_width (before after : List Nat) (header seed : Nat) :
    widest seed (before ++ header :: after) = widest (max seed header) (before ++ after) := by
  induction before generalizing seed with
  | nil => rfl
  | cons w ws ih =>
    simp only [List.cons_append, widest, ih, Nat.max_right_comm]

end Scout.Markdown.Table

namespace Scout.Markdown.InlineCode

-- The Rust renderer scans the sorted backtick run widths starting at one.
def firstGap (k : Nat) : List Nat → Nat
  | [] => k
  | w :: ws => firstGap (if w = k then k + 1 else k) ws

private theorem absent (xs : List Nat) (k : Nat) (h : k ∉ xs) : firstGap k xs = k := by
  induction xs with
  | nil => rfl
  | cons w ws ih =>
    simp only [List.mem_cons, not_or] at h
    simp [firstGap, Ne.symm h.1, ih h.2]

theorem firstGap_spec (xs : List Nat) (ordered : xs.Pairwise (· ≤ ·)) (k : Nat) :
    k ≤ firstGap k xs ∧ firstGap k xs ∉ xs ∧
    ∀ i, k ≤ i → i < firstGap k xs → i ∈ xs := by
  induction xs generalizing k with
  | nil => simp [firstGap]
  | cons w ws ih =>
    obtain ⟨after, tail⟩ := List.pairwise_cons.mp ordered
    by_cases eq : w = k
    · subst w
      obtain ⟨lower, missing, covered⟩ := ih tail (k+1)
      simp [firstGap, List.mem_cons, not_or]
      refine ⟨by omega, ⟨by omega, missing⟩, ?_⟩
      intro i lo hi
      by_cases e : i = k
      · exact Or.inl e
      · exact Or.inr (covered i (by omega) hi)
    · simp [firstGap, eq, List.mem_cons, not_or]
      obtain ⟨lower, missing, covered⟩ := ih tail k
      refine ⟨lower, ⟨?_, missing⟩, fun i lo hi => Or.inr (covered i lo hi)⟩
      by_cases smaller : w < k
      · omega
      · have none : k ∉ ws := fun member => by have := after k member; omega
        rw [absent ws k none]
        exact Ne.symm eq

end Scout.Markdown.InlineCode

namespace Scout.Markdown.TreeFence

-- True denotes a backtick. Each row contributes its path, optional size
-- annotation (all non-backticks), and one non-backtick line terminator.
def longest (current : Nat) : List Bool → Nat
  | [] => current
  | true :: rest => longest (current + 1) rest
  | false :: rest => max current (longest 0 rest)

theorem split_at_separator (left right : List Bool) (k : Nat) :
    longest k (left ++ false :: right) = max (longest k left) (longest 0 right) := by
  induction left generalizing k with
  | nil => rfl
  | cons b xs ih => cases b <;> simp [longest, ih, Nat.max_assoc]

private theorem padding (n : Nat) (tail : List Bool) :
    longest 0 (List.replicate n false ++ tail) = longest 0 tail := by
  induction n with
  | zero => rfl
  | succ n ih => simp [List.replicate_succ, longest, ih]

def rows : List (List Bool × Nat) → List Bool
  | [] => []
  | (path, paddingBytes) :: tail =>
      path ++ false :: (List.replicate paddingBytes false ++ rows tail)

theorem tree_fence (entries : List (List Bool × Nat)) :
    longest 0 (rows entries) = (entries.map (fun e => longest 0 e.1)).foldr max 0 := by
  induction entries with
  | nil => rfl
  | cons head tail ih =>
    rcases head with ⟨path, size⟩
    simp [rows, split_at_separator, padding, ih]

end Scout.Markdown.TreeFence

namespace Scout.LinkScheme

-- Deleting controls or spaces anywhere in a destination cannot move another
-- character across the first colon. The application also retains that colon.
theorem filter_scheme_prefix (keep : Char → Bool) (colon : keep ':' = true)
    (url : List Char) :
    (url.filter keep).takeWhile (· != ':') =
      (url.takeWhile (· != ':')).filter keep := by
  induction url with
  | nil => rfl
  | cons c cs ih =>
    by_cases eq : c = ':'
    · subst c
      simp [colon]
    · have different : (c != ':') = true := by simp [eq]
      cases kept : keep c <;> simp [kept, different, ih]

end Scout.LinkScheme

namespace Scout.Markdown

-- The closing-line recognizer has consumed indentation and all fence markers.
theorem fill_closing_padding (padding : List UInt8)
    (onlyPadding : ∀ b ∈ padding, b = 9 ∨ b = 32) :
    padding.map (fun b => if b = 9 then 32 else b) = List.replicate padding.length 32 := by
  induction padding with
  | nil => rfl
  | cons b rest ih =>
    have tail : ∀ c ∈ rest, c = 9 ∨ c = 32 := fun c h => onlyPadding c (by simp [h])
    rcases onlyPadding b (by simp) with rfl | rfl <;> simp [ih tail, List.replicate_succ]

end Scout.Markdown

namespace Scout.Markdown.IssueLabels

-- Each label is already escaped. A token denotes an entire output fragment;
-- a label may denote zero bytes. The old buffer always emitted a nonempty
-- opening delimiter before its first label.
inductive Part (α : Type) where
  | opener | separator | label (value : α) | closer

def appendLabel (acc : List (Part α)) (value : α) : List (Part α) :=
  acc ++ [if acc.isEmpty then .opener else .separator, .label value]

def buffered (labels : List α) : List (Part α) :=
  let pieces := labels.foldl appendLabel []
  if pieces.isEmpty then [] else pieces ++ [.closer]

theorem append_rest (written : List (Part α)) (h : written ≠ []) (rest : List α) :
    rest.foldl appendLabel written =
    written ++ rest.flatMap (fun value => [.separator, .label value]) := by
  induction rest generalizing written with
  | nil => simp
  | cons value rest ih =>
    rw [List.foldl_cons, ih _ (by simp [appendLabel])]
    cases written with
    | nil => contradiction
    | cons x xs => simp [appendLabel, List.append_assoc]

theorem direct_labels (labels : List α) :
    buffered labels = match labels with
      | [] => []
      | first :: rest => [.opener, .label first] ++
          rest.flatMap (fun value => [.separator, .label value]) ++ [.closer] := by
  cases labels with
  | nil => rfl
  | cons first rest =>
    unfold buffered
    rw [List.foldl_cons, append_rest _ (by simp [appendLabel])]
    simp [appendLabel]

end Scout.Markdown.IssueLabels

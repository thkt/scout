-- Fetcher::page after a successful HTTP download. The disabled/forced error
-- actually occurs before the download. A source identifies the document read,
-- not the result of Readability extraction or endpoint discovery.
namespace Scout.Render

-- Historical model of discovery by command name followed by absolute installation paths.
theorem first_browser_in_platform_order (commands paths : List α)
    (absolute : α → Bool) (which installed : α → Option β)
    (relativeNames : ∀ x ∈ commands, absolute x = false)
    (absolutePaths : ∀ x ∈ paths, absolute x = true) :
    (commands ++ paths).findSome? (fun x => if absolute x then installed x else which x) =
      (commands.findSome? which).or (paths.findSome? installed) := by
  rw [List.findSome?_append]
  congr 1
  · induction commands <;> simp_all [List.findSome?]
  · induction paths <;> simp_all [List.findSome?]

-- Lightpanda uses the explicit override first. Otherwise it picks the first
-- executable on PATH and canonicalizes only that entry.
def lightpandaPath (override : Option α) (dirs : List α) (executable : α → Bool)
    (canonical : α → Option β) : Option β :=
  (override.orElse fun _ => dirs.find? executable).bind canonical

theorem lightpanda_override (p : α) (dirs : List α) (executable : α → Bool)
    (canonical : α → Option β) :
    lightpandaPath (some p) dirs executable canonical = canonical p := rfl

theorem lightpanda_first_executable (before after : List α) (p : α) (executable : α → Bool)
    (canonical : α → Option β) (skip : ∀ q ∈ before, executable q = false)
    (hit : executable p = true) :
    lightpandaPath none (before ++ p :: after) executable canonical = canonical p := by
  simp [lightpandaPath, List.find?_append, List.find?_eq_none.mpr (by simpa using skip), hit]

inductive Browser where
  | disabled | fails | succeeds
  deriving DecidableEq

inductive Source where
  | downloaded | rendered
  deriving DecidableEq

structure Page where
  article : Source
  endpointDocument : Option Source
  decodeUncertain : Bool
  deriving DecidableEq

structure Trace where
  browserCalls : Nat
  page : Option Page -- none means an explicit rendering error
  deriving DecidableEq

def page (body metadata : Source) (agent uncertain : Bool) : Option Page :=
  some ⟨body, if agent then some metadata else none, uncertain⟩

-- The two old call sites, in execution order. A successful early attempt
-- replaces the whole HTML document. A successful late attempt replaces only
-- the article. Neither disabled code path calls the browser.
def twoSites (browser : Browser) (forced plain shell raw thin agent uncertain : Bool) : Trace :=
  let original := page .downloaded .downloaded agent uncertain
  if forced && browser == .disabled then ⟨0, none⟩
  else if plain && !forced then ⟨0, some ⟨.downloaded, none, uncertain⟩⟩
  else if forced || shell then
    match browser with
    | .disabled => ⟨0, original⟩
    | .fails => ⟨1, if forced then none else original⟩
    | .succeeds => ⟨1, page .rendered .rendered agent false⟩
  else if !raw && thin then
    match browser with
    | .disabled => ⟨0, original⟩
    | .fails => ⟨1, original⟩
    | .succeeds => ⟨1, page .rendered .downloaded agent false⟩
  else ⟨0, original⟩

-- The single call site. A missing article defers extraction; a cached article
-- permits a render only for a thin automatic extraction. A successful render
-- with a cached article leaves the document used for endpoint discovery intact.
def oneSite (browser : Browser) (forced plain shell raw thin agent uncertain : Bool) : Trace :=
  if forced && browser == .disabled then ⟨0, none⟩
  else if plain && !forced then ⟨0, some ⟨.downloaded, none, uncertain⟩⟩
  else
    let cached : Option Source := if forced || shell then none else some .downloaded
    let attempt := cached.isNone || (!raw && thin)
    let called := attempt && browser != .disabled
    let success := called && browser == .succeeds
    let document := if success && cached.isNone then Source.rendered else .downloaded
    let article := if success && cached.isSome then some .rendered else cached
    ⟨called.toNat, if called && browser == .fails && forced then none
      else page (article.getD document) document agent (uncertain && !success)⟩

theorem same_dispatch (browser forced plain shell raw thin agent uncertain) :
    twoSites browser forced plain shell raw thin agent uncertain =
    oneSite browser forced plain shell raw thin agent uncertain := by
  cases browser <;> cases forced <;> cases plain <;> cases shell <;>
    cases raw <;> cases thin <;> cases uncertain <;> rfl

-- A successful late render can deliver content from a different document
-- than the one inspected for the site's advertised search endpoint.
example : oneSite .succeeds false false false false true true true =
    ⟨1, some ⟨.rendered, some .downloaded, false⟩⟩ := rfl

-- The list renderer counts direct list items; other DOM children do not enter this sequence.
def incrementMarker (limit start : Nat) : Nat → Nat
  | 0 => start
  | n + 1 => min limit (incrementMarker limit start n + 1)

theorem list_marker_at (limit start n : Nat) (bounded : start ≤ limit) :
    incrementMarker limit start n = min limit (start + n) := by
  induction n with
  | zero => simp [incrementMarker, Nat.min_eq_right bounded]
  | succ n ih => simp only [incrementMarker, ih]; omega

-- At a non-verbatim child boundary, the old renderer removed excess line
-- feeds from the left fragment first, then skipped the excess on the right.
-- The new renderer gives the right fragment up to two slots before the left.
theorem child_boundary_slices (bodyLen left right : Nat) :
    let excess := left + right - 2
    let dropLeft := min left excess
    bodyLen + left - dropLeft = min (bodyLen + left) (bodyLen + (2 - right)) ∧
      excess - dropLeft = right - 2 := by
  dsimp
  omega

-- The scanner supplies one Boolean per visible character (true for whitespace).
-- Tags and skipped script/style text produce no events.
def eagerThin (limit count : Nat) (inWhitespace : Bool) : List Bool → Bool
  | [] => true
  | true :: rest => eagerThin limit (count + (!inWhitespace).toNat) true rest
  | false :: rest => count + 1 < limit && eagerThin limit (count + 1) false rest

def pendingThin (limit count : Nat) (pending : Bool) : List Bool → Bool
  | [] => true
  | true :: rest => pendingThin limit count (count != 0) rest
  | false :: rest =>
    let next := count + 1 + pending.toNat
    next < limit && pendingThin limit next false rest

-- The old counter included the pending space. It suppressed leading whitespace
-- by starting in the same state as a whitespace run.
theorem thin_scan_agrees (limit : Nat) (events : List Bool) (n : Nat) (p : Bool)
    (valid : n = 0 → p = false) :
    eagerThin limit (n + p.toNat) (n == 0 || p) events =
      pendingThin limit n p events := by
  induction events generalizing n p with
  | nil => rfl
  | cons space rest ih =>
    cases space <;> cases n <;> cases p <;>
      simp_all [eagerThin, pendingThin, ← ih]

theorem thin_from_empty (limit : Nat) (events : List Bool) :
    eagerThin limit 0 true events = pendingThin limit 0 false events :=
  thin_scan_agrees limit events 0 false (by simp)

-- At 99 visible letters, trailing whitespace alone cannot trigger the threshold.
example : pendingThin 100 99 false [true] = true := rfl
example : pendingThin 100 99 false [true, false] = false := rfl

end Scout.Render

namespace Scout.RawPreformatted

-- The DOM classifier supplies visible text/line breaks as byte chunks.
-- An ignored subtree contributes nothing; a group visits children before siblings.
inductive Forest where
  | empty
  | chunk (bytes : List UInt8) (rest : Forest)
  | ignored (children rest : Forest)
  | group (children rest : Forest)

def rendered : Forest → List UInt8
  | .empty => []
  | .chunk bs rest => bs ++ rendered rest
  | .ignored _ rest => rendered rest
  | .group children rest => rendered children ++ rendered rest

def write (out : List UInt8) : Forest → List UInt8
  | .empty => out
  | .chunk bs rest => write (out ++ bs) rest
  | .ignored _ rest => write out rest
  | .group children rest => write (write out children) rest

theorem write_agrees (forest : Forest) (out : List UInt8) :
    write out forest = out ++ rendered forest := by
  induction forest generalizing out <;> simp_all [write, rendered, List.append_assoc]

end Scout.RawPreformatted

namespace Scout.Render

-- Article extraction calls after decoding, excluding conversion of the
-- selected article to Markdown. An early attempt has no cached article.
def extractionInputs (browser : Browser) (forced plain shell raw thin : Bool) : List Source :=
  if (forced && browser == .disabled) || (plain && !forced) then []
  else if forced || shell then
    match browser with
    | .succeeds => [.rendered]
    | .fails => if forced then [] else [.downloaded]
    | .disabled => [.downloaded]
  else if !raw && thin && browser == .succeeds then [.downloaded, .rendered]
  else [.downloaded]

theorem never_extract_same_source_twice (browser forced plain shell raw thin) :
    (extractionInputs browser forced plain shell raw thin).Nodup ∧
    (extractionInputs browser forced plain shell raw thin).length ≤ 2 := by
  cases browser <;> cases forced <;> cases plain <;> cases shell <;>
    cases raw <;> cases thin <;> decide

theorem last_extraction_supplies_html (browser forced plain shell raw thin agent uncertain)
    (html : plain && !forced = false) :
    (extractionInputs browser forced plain shell raw thin).getLast? =
      ((oneSite browser forced plain shell raw thin agent uncertain).page.map Page.article) := by
  cases browser <;> cases forced <;> cases plain <;> cases shell <;>
    cases raw <;> cases thin <;> simp_all [oneSite, extractionInputs, page]

end Scout.Render

namespace Scout.TableCell

-- The renderer classifies each scalar before escaping one table cell.
inductive Token | cr | lf | space | tab | pipe | slash | other (c : Char)
  deriving DecidableEq

def padding : Token → Bool
  | .cr | .lf | .space | .tab => true
  | _ => false

def emit : Token → List Token
  | .cr => []
  | .lf => [.space]
  | .pipe => [.slash, .pipe]
  | c => [c]

-- Reversing the escaped token handles right trimming, including the pipe
-- that emits two distinct non-padding characters.
def oriented (back : Bool) (c : Token) :=
  if back then (emit c).reverse else emit c

theorem skip_padding (back : Bool) (xs : List Token) :
    (xs.dropWhile padding).flatMap (oriented back) =
      (xs.flatMap (oriented back)).dropWhile padding := by
  induction xs with
  | nil => rfl
  | cons c tail ih =>
    cases back <;> cases c <;> simp_all [oriented, emit, padding, List.dropWhile]

theorem trim_commutes (xs : List Token) :
    (((xs.dropWhile padding).reverse.dropWhile padding).reverse.flatMap emit) =
      ((((xs.flatMap emit).dropWhile padding).reverse.dropWhile padding).reverse) := by
  have rev (ys : List Token) :
      ys.reverse.flatMap (oriented true) = (ys.flatMap emit).reverse :=
    List.reverse_flatMap.symm
  apply List.reverse_inj.mp
  rw [← rev, List.reverse_reverse, skip_padding true, rev]
  have front : (xs.dropWhile padding).flatMap emit = (xs.flatMap emit).dropWhile padding :=
    skip_padding false xs
  simpa only [List.reverse_reverse] using congrArg (fun ys : List Token => ys.reverse.dropWhile padding) front

end Scout.TableCell

namespace Scout.TableRows

-- The DOM walker supplies only nonempty rows. After each prefix the saved header
-- is its first thead row and the body contains every other row in source order.
theorem collect_header_step (inHead : α → Bool) (rows : List α) (row : α) :
    let header := rows.find? inHead
    let body := rows.eraseP inHead
    (if inHead row && header.isNone then (some row, body) else (header, body ++ [row])) =
      ((rows ++ [row]).find? inHead, (rows ++ [row]).eraseP inHead) := by
  induction rows with
  | nil => cases h : inHead row <;> simp [h]
  | cons first rest ih =>
    cases h : inHead first <;> cases k : inHead row <;> simp [h, k] at ih ⊢
    all_goals grind

end Scout.TableRows

namespace Scout.VisibleText

-- A completed tag updates visibility. A reversed buffer represents the
-- characters after the most recent '<' in the character-at-a-time scanner.
variable (classify : List Char → Bool → Bool)

private def byChar (hidden : Bool) (tag : Option (List Char)) : List Char → List Char
  | [] => []
  | c :: cs =>
    if c = '<' then byChar hidden (some []) cs
    else match tag with
      | some rev => if c = '>' then byChar (classify rev.reverse hidden) none cs
                    else byChar hidden (some (c :: rev)) cs
      | none => if hidden then byChar hidden none cs else c :: byChar hidden none cs

-- split_once('>') consumes through the first close. rsplit('<') selects
-- only the suffix following the last opener in that span.
mutual
  private def byTag (hidden : Bool) : List Char → List Char
    | [] => []
    | c :: cs => if c = '<' then skipTag hidden [] cs
                 else if hidden then byTag hidden cs else c :: byTag hidden cs

  private def skipTag (hidden : Bool) (rev : List Char) : List Char → List Char
    | [] => []
    | c :: cs => if c = '>' then
                   byTag (classify ((rev.takeWhile (· != '<')).reverse) hidden) cs
                 else skipTag hidden (c :: rev) cs
end

theorem tag_scan_agrees (cs : List Char) (hidden : Bool) :
    byTag classify hidden cs = byChar classify hidden none cs := by
  suffices h : ∀ h, byTag classify h cs = byChar classify h none cs ∧
      ∀ rev, skipTag classify h rev cs =
        byChar classify h (some (rev.takeWhile (· != '<'))) cs from (h hidden).1
  induction cs with
  | nil => intro h; exact ⟨rfl, fun _ => rfl⟩
  | cons c cs ih =>
    intro h
    constructor
    · by_cases lt : c = '<'
      · simpa [byTag, byChar, lt] using (ih h).2 []
      · cases h <;> simp [byTag, byChar, lt, (ih _).1]
    · intro rev
      by_cases lt : c = '<'
      · simpa [skipTag, byChar, lt] using (ih h).2 (c :: rev)
      · by_cases gt : c = '>'
        · simp [skipTag, byChar, gt, (ih _).1]
        · simpa [skipTag, byChar, lt, gt] using (ih h).2 (c :: rev)

end Scout.VisibleText

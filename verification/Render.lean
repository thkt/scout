-- Fetcher::page after a successful HTTP download. The disabled/forced error
-- actually occurs before the download. A source identifies the document read,
-- not the result of Readability extraction or endpoint discovery.
namespace Scout.Render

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

-- source is the document used for extraction and, when requested, for
-- endpoint lookup. Plain text skips the lookup.
structure Page where
  source : Source
  endpointLookup : Bool
  decodeUncertain : Bool
  deriving DecidableEq

structure Trace where
  browserCalls : Nat
  page : Option Page -- none means an explicit rendering error
  deriving DecidableEq

-- extracted records that the downloaded document already has an article. A
-- missing article defers extraction until after the browser attempt. A
-- successful render replaces the document and discards that article.
def dispatch (browser : Browser) (forced plain shell raw thin agent uncertain : Bool) : Trace :=
  if forced && browser == .disabled then ⟨0, none⟩
  else if plain && !forced then ⟨0, some ⟨.downloaded, false, uncertain⟩⟩
  else
    let extracted := !(forced || shell)
    let called := (!extracted || (!raw && thin)) && browser != .disabled
    let success := called && browser == .succeeds
    ⟨called.toNat, if called && !success && forced then none
      else some ⟨if success then .rendered else .downloaded, agent, uncertain && !success⟩⟩

theorem at_most_one_render (browser forced plain shell raw thin agent uncertain) :
    (dispatch browser forced plain shell raw thin agent uncertain).browserCalls ≤ 1 := by
  cases browser <;> cases forced <;> cases plain <;> cases shell <;>
    cases raw <;> cases thin <;> cases agent <;> cases uncertain <;> decide

theorem call_iff (browser forced plain shell raw thin agent uncertain) :
    (dispatch browser forced plain shell raw thin agent uncertain).browserCalls = 1 ↔
      browser ≠ .disabled ∧
        (forced = true ∨ (plain = false ∧ (shell = true ∨ (raw = false ∧ thin = true)))) := by
  cases browser <;> cases forced <;> cases plain <;> cases shell <;>
    cases raw <;> cases thin <;> cases agent <;> cases uncertain <;> decide

theorem explicit_failure_iff (browser forced plain shell raw thin agent uncertain) :
    (dispatch browser forced plain shell raw thin agent uncertain).page = none ↔
      forced = true ∧ browser ≠ .succeeds := by
  cases browser <;> cases forced <;> cases plain <;> cases shell <;>
    cases raw <;> cases thin <;> cases agent <;> cases uncertain <;> decide

-- The rendered document supplies the page exactly when the one browser call
-- succeeds. It then serves extraction and endpoint lookup alike.
theorem rendered_iff (browser forced plain shell raw thin agent uncertain) :
    let trace := dispatch browser forced plain shell raw thin agent uncertain
    trace.page.map Page.source = some .rendered ↔
      trace.browserCalls = 1 ∧ browser = .succeeds := by
  cases browser <;> cases forced <;> cases plain <;> cases shell <;>
    cases raw <;> cases thin <;> cases agent <;> cases uncertain <;> decide

theorem render_clears_uncertainty (browser forced plain shell raw thin agent uncertain)
    (page : Page)
    (returned : (dispatch browser forced plain shell raw thin agent uncertain).page = some page) :
    page.decodeUncertain = (uncertain && page.source == .downloaded) := by
  cases browser <;> cases forced <;> cases plain <;> cases shell <;>
    cases raw <;> cases thin <;> cases uncertain <;> simp_all [dispatch] <;>
    subst returned <;> rfl

def dispatchWithRecovery (browser : Browser)
    (forced plain shell raw thin agent uncertain recovered : Bool) : Trace :=
  if recovered && !forced && !plain && !raw then
    ⟨0, some ⟨.downloaded, agent, uncertain⟩⟩
  else dispatch browser forced plain shell raw thin agent uncertain

inductive RenderPlan where
  | ready | forced | shell | thin
  deriving DecidableEq

def plan (forced shell raw thin recovered : Bool) : RenderPlan :=
  if forced then .forced
  else if !raw && recovered then .ready
  else if shell then .shell
  else if !raw && thin then .thin
  else .ready

def resolve (browser : Browser) (p : RenderPlan) (agent uncertain : Bool) : Trace :=
  let original := some (Page.mk .downloaded agent uncertain)
  if p == .ready then ⟨0, original⟩
  else match browser with
    | .disabled => ⟨0, if p == .forced then none else original⟩
    | .fails => ⟨1, if p == .forced then none else original⟩
    | .succeeds => ⟨1, some ⟨.rendered, agent, false⟩⟩

theorem plan_preserves_dispatch (browser forced plain shell raw thin agent uncertain recovered) :
    (if plain && !forced then Trace.mk 0 (some ⟨.downloaded, false, uncertain⟩)
     else resolve browser (plan forced shell raw thin recovered) agent uncertain) =
    dispatchWithRecovery browser forced plain shell raw thin agent uncertain recovered := by
  cases browser <;> cases forced <;> cases plain <;> cases shell <;> cases raw <;>
    cases thin <;> cases recovered <;> cases uncertain <;> rfl

theorem recovery_call_iff (browser forced plain shell raw thin agent uncertain recovered) :
    (dispatchWithRecovery browser forced plain shell raw thin agent uncertain recovered).browserCalls = 1 ↔
      browser ≠ .disabled ∧ (forced = true ∨ (plain = false ∧ (raw = true ∨ recovered = false) ∧
        (shell = true ∨ (raw = false ∧ thin = true)))) := by
  unfold dispatchWithRecovery
  split <;> simp only [call_iff] <;> grind

theorem recovered_shell_skips_browser :
    (dispatch .succeeds false false true false false true false).browserCalls = 1 ∧
    (dispatchWithRecovery .succeeds false false true false false true false true).browserCalls = 0 :=
  by decide

-- The list renderer counts direct list items; other DOM children do not enter this sequence.
def incrementMarker (limit start : Nat) : Nat → Nat
  | 0 => start
  | n + 1 => min limit (incrementMarker limit start n + 1)

theorem list_marker_at (limit start n : Nat) (bounded : start ≤ limit) :
    incrementMarker limit start n = min limit (start + n) := by
  induction n with
  | zero => simp [incrementMarker, Nat.min_eq_right bounded]
  | succ n ih => simp only [incrementMarker, ih]; omega

-- The scanner supplies one Boolean per visible character (true for whitespace).
-- Tags and skipped script/style text produce no events. A whitespace run counts
-- once, when the next visible character arrives. Leading whitespace is free.
def pendingThin (limit count : Nat) (pending : Bool) : List Bool → Bool
  | [] => true
  | true :: rest => pendingThin limit count (count != 0) rest
  | false :: rest =>
    let next := count + 1 + pending.toNat
    next < limit && pendingThin limit next false rest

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
      ((dispatch browser forced plain shell raw thin agent uncertain).page.map Page.source) := by
  cases browser <;> cases forced <;> cases plain <;> cases shell <;>
    cases raw <;> cases thin <;> simp_all [dispatch, extractionInputs]

end Scout.Render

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

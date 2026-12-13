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

def dispatch (browser : Browser) (js plain agent uncertain : Bool) : Trace :=
  if js then
    match browser with
    | .disabled => ⟨0, none⟩
    | .fails => ⟨1, none⟩
    | .succeeds => ⟨1, some ⟨.rendered, agent, false⟩⟩
  else ⟨0, some ⟨.downloaded, agent && !plain, uncertain⟩⟩

theorem default_preserves_download (browser plain agent uncertain) :
    dispatch browser false plain agent uncertain =
      ⟨0, some ⟨.downloaded, agent && !plain, uncertain⟩⟩ := rfl

theorem at_most_one_render (browser js plain agent uncertain) :
    (dispatch browser js plain agent uncertain).browserCalls ≤ 1 := by
  cases browser <;> cases js <;> simp [dispatch]

theorem call_iff (browser js plain agent uncertain) :
    (dispatch browser js plain agent uncertain).browserCalls = 1 ↔
      js = true ∧ browser ≠ .disabled := by
  cases browser <;> cases js <;> simp [dispatch]

theorem explicit_failure_iff (browser js plain agent uncertain) :
    (dispatch browser js plain agent uncertain).page = none ↔
      js = true ∧ browser ≠ .succeeds := by
  cases browser <;> cases js <;> simp [dispatch]

theorem rendered_iff (browser js plain agent uncertain) :
    (dispatch browser js plain agent uncertain).page.map Page.source = some .rendered ↔
      js = true ∧ browser = .succeeds := by
  cases browser <;> cases js <;> simp [dispatch]

theorem render_clears_uncertainty (agent uncertain) :
    dispatch .succeeds true false agent uncertain =
      ⟨1, some ⟨.rendered, agent, false⟩⟩ := rfl

-- The list renderer counts direct list items; other DOM children do not enter this sequence.
def incrementMarker (limit start : Nat) : Nat → Nat
  | 0 => start
  | n + 1 => min limit (incrementMarker limit start n + 1)

theorem list_marker_at (limit start n : Nat) (bounded : start ≤ limit) :
    incrementMarker limit start n = min limit (start + n) := by
  induction n with
  | zero => simp [incrementMarker, Nat.min_eq_right bounded]
  | succ n ih => simp only [incrementMarker, ih]; omega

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

def extractionInputs (browser : Browser) (js plain : Bool) : List Source :=
  if js then (if browser == .succeeds then [.rendered] else [])
  else if plain then [] else [.downloaded]

theorem at_most_one_extraction (browser js plain) :
    (extractionInputs browser js plain).length ≤ 1 := by
  cases browser <;> cases js <;> cases plain <;> decide

theorem extraction_supplies_html (browser js plain agent uncertain)
    (html : plain && !js = false) :
    (extractionInputs browser js plain).head? =
      (dispatch browser js plain agent uncertain).page.map Page.source := by
  cases browser <;> cases js <;> cases plain <;> simp_all [dispatch, extractionInputs]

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

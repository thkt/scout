-- Fetcher::page after a successful HTTP download. The disabled/forced error
-- actually occurs before the download. A source identifies the document read,
-- not the result of Readability extraction or endpoint discovery.
namespace Scout.Render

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

end Scout.Render

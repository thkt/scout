namespace Scout.Download

-- Each response includes the outcome of checking its Location, if needed.
inductive Hop where
  | success | error | invalidLocation | validRedirect

inductive Stop where
  | body | error | invalidLocation | cap
  deriving DecidableEq

-- A validated initial URL permits one hop even when the redirect cap is zero.
-- Its response is the final response for that hop, including any HTTPS retry.
def follow (remaining : Nat) (respond : Nat → Hop) : Nat × Stop :=
  match respond 0 with
  | .success => (1, .body)
  | .error => (1, .error)
  | .invalidLocation => (1, .invalidLocation)
  | .validRedirect => match remaining with
    | 0 => (1, .cap)
    | n + 1 =>
      let rest := follow n (fun i => respond (i + 1))
      (rest.1 + 1, rest.2)

theorem request_bound (remaining : Nat) (respond : Nat → Hop) :
    1 ≤ (follow remaining respond).1 ∧ (follow remaining respond).1 ≤ remaining + 1 := by
  induction remaining generalizing respond with
  | zero => cases h : respond 0 <;> simp [follow, h]
  | succ n ih =>
    have bound := ih (fun i => respond (i + 1))
    cases h : respond 0 <;> simp [follow, h] <;> omega

-- At the cap a malformed Location still fails before another GET can be sent.
example : follow 0 (fun _ => .invalidLocation) = (1, .invalidLocation) := rfl
example : follow 0 (fun _ => .validRedirect) = (1, .cap) := rfl

-- One hop can include a second GET. After the initial HTTP 500, checking the
-- upgraded URL can fail before dispatch. A dispatched retry is HTTPS-only.
inductive Initial where
  | ordinary (response : Hop) | upgradeRefused | upgraded (response : Hop)

def download (cap : Nat) (first : Initial) (later : Nat → Hop) : Nat × Stop :=
  let (response, extra) := match first with
    | .ordinary h => (h, 0)
    | .upgradeRefused => (.error, 0)
    | .upgraded h => (h, 1)
  let (hops, stop) := follow cap (fun | 0 => response | i + 1 => later i)
  (hops + extra, stop)

-- Counts from the initial GET. Validation that prevents it has cost zero.
theorem wire_request_bound (cap : Nat) (first : Initial) (later : Nat → Hop) :
    1 ≤ (download cap first later).1 ∧ (download cap first later).1 ≤ cap + 2 := by
  have bounded (h : Hop) := request_bound cap (fun | 0 => h | i + 1 => later i)
  cases first with
  | ordinary h | upgraded h => have := bounded h; simp only [download]; omega
  | upgradeRefused => have := bounded .error; simp only [download]; omega

theorem all_redirects (cap : Nat) : follow cap (fun _ => .validRedirect) = (cap + 1, .cap) := by
  induction cap with
  | zero => rfl
  | succ n ih => simp [follow, ih]

theorem upgraded_chain_attains_bound (cap : Nat) :
    download cap (.upgraded .validRedirect) (fun _ => .validRedirect) = (cap + 2, .cap) := by
  have same : (fun (i : Nat) => match i with | 0 => Hop.validRedirect | _ + 1 => .validRedirect)
      = (fun _ => .validRedirect) := by funext i; cases i <;> rfl
  simp [download, same, all_redirects]

example : download 0 (.upgraded .success) (fun _ => .error) = (2, .body) := rfl

-- URL parsing supplies the boundaries of the serialized authority. Removing
-- the userinfo interval keeps the canonical prefix and the host-through-end
-- suffix for every possible sequence of bytes in each component.
theorem omit_userinfo (before userinfo suffix : List UInt8) :
    let raw := before ++ userinfo ++ suffix
    raw.take before.length ++ raw.drop (before.length + userinfo.length) =
      before ++ suffix := by
  simp [List.append_assoc]

end Scout.Download

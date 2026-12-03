namespace Scout.Download

-- Each response includes the outcome of checking its Location, if needed.
inductive Hop where
  | success | error | invalidLocation | validRedirect

inductive Stop where
  | body | error | invalidLocation | cap
  deriving DecidableEq

-- A validated initial URL permits one request even when the redirect cap is zero.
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

end Scout.Download

namespace Scout.Download

-- URL parsing supplies the boundaries of the serialized authority. Removing
-- the userinfo interval keeps the canonical prefix and the host-through-end
-- suffix for every possible sequence of bytes in each component.
theorem omit_userinfo (before userinfo suffix : List UInt8) :
    let raw := before ++ userinfo ++ suffix
    raw.take before.length ++ raw.drop (before.length + userinfo.length) =
      before ++ suffix := by
  simp [List.append_assoc]

end Scout.Download

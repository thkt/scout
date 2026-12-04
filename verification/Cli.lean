import Std

namespace Scout.Cli

-- On a clap usage error, args_os skips argv[0]. The first "--" ends option
-- recognition even if clap stopped parsing before reaching the delimiter.
inductive Token | json | delimiter | other deriving DecidableEq
def jsonBeforeEnd : List Token → Bool
  | [] | .delimiter :: _ => false
  | .json :: _ => true
  | .other :: args => jsonBeforeEnd args

theorem json_before_end (args : List Token) :
    jsonBeforeEnd args = (args.takeWhile (· != .delimiter)).contains .json := by
  induction args with
  | nil => rfl
  | cons arg args ih =>
    have hj : (Token.json != .delimiter) = true := rfl
    have ho : (Token.other != .delimiter) = true := rfl
    cases arg <;> simp [jsonBeforeEnd, ih, List.takeWhile, hj, ho]

theorem positional_suffix_ignored (pre suffix : List Token) :
    jsonBeforeEnd (pre ++ .delimiter :: suffix) = jsonBeforeEnd pre := by
  induction pre with
  | nil => rfl
  | cons arg rest ih => cases arg <;> simp [jsonBeforeEnd, ih]

example : [Token.delimiter, .json].contains .json = true ∧
    jsonBeforeEnd [.delimiter, .json] = false := by decide

inductive Positional | literal | dash | omitted deriving DecidableEq

-- read_args decides once, before resolving any position in argument order.
def preflight (terminal : Bool) (args : List Positional) : Bool :=
  args.any fun arg => match arg with
    | .literal => false
    | .dash => true
    | .omitted => !terminal

theorem read_iff (terminal : Bool) (args : List Positional) :
    preflight terminal args = true ↔
    .dash ∈ args ∨ terminal = false ∧ .omitted ∈ args := by
  induction args with
  | nil => simp [preflight]
  | cons arg tail ih =>
    cases terminal <;> cases arg <;>
      simp_all [preflight, List.any_cons, or_comm]

-- A terminal omission can precede an explicit stdin consumer. In that
-- resolver state a read failure is observable before the omission diagnostic.
example : preflight true [.omitted, .dash] = true ∧ preflight true [.omitted] = false := by decide

-- A validated setting supplies an optional INFO event. from_env_with reads in
-- declaration order and publishes these events only after the last success.
def configStartup (settings : List (Except ε (Option α))) :
    Except ε (List (Option α)) × List α :=
  let result := settings.mapM id
  (result, match result with
    | .ok values => values.filterMap id
    | .error _ => [])

private theorem read_valid_settings (settings : List (Option α)) :
    (settings.map (Except.ok (ε := ε))).mapM id = Except.ok settings := by
  induction settings <;> simp_all <;> rfl

theorem valid_overrides_in_order (settings : List (Option α)) :
    configStartup (ε := ε) (settings.map Except.ok) = (.ok settings, settings.filterMap id) := by
  rw [configStartup, read_valid_settings]

theorem first_invalid_discards_overrides (before : List (Option α)) (err : ε)
    (rest : List (Except ε (Option α))) :
    configStartup (before.map Except.ok ++ .error err :: rest) = (.error err, []) := by
  rw [configStartup, List.mapM_append, read_valid_settings, List.mapM_cons]
  rfl

inductive WriteOutcome | written | brokenPipe | failed
  deriving DecidableEq

-- emit_success used to test for a written partial result before calling stdout_exit.
-- The single match also preserves whether the IO_ERROR diagnostic is emitted.
theorem stdout_exit_agrees (write : WriteOutcome) (degraded : Bool) :
    (match write with
     | .written => (if degraded then 1 else 0, false)
     | .brokenPipe => (0, false)
     | .failed => (74, true)) =
    (if write == .written && degraded then (1, false)
     else if write == .failed then (74, true) else (0, false)) := by
  cases write <;> cases degraded <;> decide

-- Model the optional fields between message and retryable in ScoutError::json_line.
-- Text escaping and the literal field names are checked against the Rust serializer.
inductive DiagnosticField | hint (text : String) | candidates (values : List String)
  deriving DecidableEq

def optionalFields (hint : Option String) (choices : List String) : List DiagnosticField :=
  (hint.map .hint).toList ++ (if choices.isEmpty then [] else [.candidates choices])

theorem optional_fields_injective (h k : Option String) (xs ys : List String) :
    optionalFields h xs = optionalFields k ys ↔ h = k ∧ xs = ys := by
  cases h <;> cases k <;> cases xs <;> cases ys <;> simp [optionalFields]

example : optionalFields (some "") [""] ≠ optionalFields none [] := by decide

end Scout.Cli

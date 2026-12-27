import Std

namespace Scout.Cli

-- On a clap usage error, args_os skips argv[0]. The first "--" ends option
-- recognition even if clap stopped parsing before reaching the delimiter.
inductive Token | json | evidence | delimiter | other deriving DecidableEq
def jsonBeforeEnd : List Token → Bool
  | [] | .delimiter :: _ => false
  | .json :: _ | .evidence :: _ => true
  | .other :: args => jsonBeforeEnd args

theorem json_before_end (args : List Token) :
    jsonBeforeEnd args = (args.takeWhile (· != .delimiter)).any (fun t => t == .json || t == .evidence) := by
  induction args with
  | nil => rfl
  | cons arg args ih =>
    cases arg <;> first | rfl | exact ih

theorem positional_suffix_ignored (pre suffix : List Token) :
    jsonBeforeEnd (pre ++ .delimiter :: suffix) = jsonBeforeEnd pre := by
  induction pre with
  | nil => rfl
  | cons arg rest ih => cases arg <;> simp [jsonBeforeEnd, ih]

example : [Token.delimiter, .json].contains .json = true ∧
    jsonBeforeEnd [.delimiter, .json] = false := by decide

inductive Positional | literal | dash | omitted deriving DecidableEq

-- read_arg handles a single URL or query. A multi-query search rejects
-- a dash before calling the resolver.
inductive Input | argument | stdin | missing deriving DecidableEq

def resolve (terminal : Bool) : Positional → Input
  | .literal => .argument
  | .omitted => if terminal then .missing else .stdin
  | .dash => .stdin

theorem read_iff (terminal : Bool) (arg : Positional) :
    resolve terminal arg = .stdin ↔
    arg = .dash ∨ terminal = false ∧ arg = .omitted := by
  cases terminal <;> cases arg <;> decide

theorem missing_iff (terminal : Bool) (arg : Positional) :
    resolve terminal arg = .missing ↔ terminal = true ∧ arg = .omitted := by
  cases terminal <;> cases arg <;> decide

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

-- Model the optional fields between message and retryable in a JSON diagnostic.
-- Text escaping and the literal field names are checked against the Rust serializer.
inductive DiagnosticField (α : Type) | hint (text : String) | attempts (values : List α)
  deriving DecidableEq

def optionalFields (hint : Option String) (history : List α) : List (DiagnosticField α) :=
  (hint.map .hint).toList ++ (if history.isEmpty then [] else [.attempts history])

theorem optional_fields_injective (h k : Option String) (xs ys : List α) :
    optionalFields h xs = optionalFields k ys ↔ h = k ∧ xs = ys := by
  cases h <;> cases k <;> cases xs <;> cases ys <;> simp [optionalFields]

example : optionalFields (some "") [""] ≠ optionalFields none [] := by decide

end Scout.Cli

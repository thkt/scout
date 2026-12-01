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

-- The scheduler supplies the winning branch. Once a signal wins, the value
-- or error from draining (or the lack of one at timeout) is discarded.
inductive Signal | int | term deriving DecidableEq
inductive Winner (ε α) | command (result : Except ε α) | interrupt (signal : Signal)
def finish (classify : Signal → ε) : Winner ε α → Option (Except ε α) → Except ε α
  | .command result, _ => result
  | .interrupt signal, _ => .error (classify signal)

theorem drain_cannot_replace_interrupt (classify : Signal → ε) (s : Signal)
    (drained : Option (Except ε α)) :
    finish classify (.interrupt s) drained = .error (classify s) := rfl

-- If both futures are ready, command completion and signal cancellation can
-- have different observable outcomes. No deterministic tie-break is assumed.
example : finish (fun _ => 130) (.command (.ok 0)) none ≠
    finish (fun _ => 130) (.interrupt .int) (some (.ok 0)) := by intro h; cases h

end Scout.Cli

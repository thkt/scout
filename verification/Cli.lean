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

end Scout.Cli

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

end Scout.Cli

namespace Scout.Cli

-- Successful writes of all chunks, before interpreting an I/O failure.
def stdoutWrites (body : List UInt8) : List (List UInt8) :=
  match body.getLast? with
  | none => []
  | some last => if last = 10 then [body] else [body, [10]]

theorem stdout_framing_idempotent (body : List UInt8) :
    (stdoutWrites (stdoutWrites body).flatten).flatten = (stdoutWrites body).flatten := by
  cases h : body.getLast? with
  | none => simp [stdoutWrites, h]
  | some last =>
    by_cases newline : last = 10 <;> simp [stdoutWrites, h, newline]

end Scout.Cli

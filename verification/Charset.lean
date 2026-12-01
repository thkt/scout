namespace Scout.Charset

-- Content-Type parameter boundaries. A cell gives the next state. Only * cuts.
--
-- State    | ;        | "       | backslash | other
-- Outside  | outside* | quoted  | outside   | outside
-- Quoted   | quoted   | outside | escaped   | quoted
-- Escaped  | quoted   | quoted  | quoted    | quoted
--
-- Single quotes are ordinary characters. An unclosed double quote keeps the
-- remaining semicolons inside the same field. This scanner locates separators;
-- it does not validate the rest of the header or prove which encoding was used.
inductive State where | outside | quoted | escaped
inductive Token where | semi | quote | slash | other

def step : State → Token → State × Bool
  | .outside, .semi => (.outside, true)
  | .outside, .quote | .escaped, _ => (.quoted, false)
  | .quoted, .quote => (.outside, false)
  | .quoted, .slash => (.escaped, false)
  | s, _ => (s, false)

def cuts (s : State) : List Token → List Bool
  | [] => []
  | t :: ts => (step s t).2 :: cuts (step s t).1 ts

-- A well-formed quoted string contains ordinary characters, semicolons,
-- and backslash-escaped pairs. A pair may include another backslash or quote.
inductive Piece where | ordinary | semicolon | escaped (t : Token)

def payload : List Piece → List Token
  | [] => []
  | .ordinary :: xs => .other :: payload xs
  | .semicolon :: xs => .semi :: payload xs
  | .escaped t :: xs => .slash :: t :: payload xs

theorem inside_payload (xs : List Piece) (suffix : List Token) :
    cuts .quoted (payload xs ++ suffix) =
    List.replicate (payload xs).length false ++ cuts .quoted suffix := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    cases x <;> simp [payload, cuts, step, List.replicate_succ, ih]

-- Every position from the opening through the closing quote is protected.
-- The suffix has exactly the cuts it would have starting outside.
theorem quoted_separators (xs : List Piece) (suffix : List Token) :
    cuts .outside (.quote :: (payload xs ++ .quote :: suffix)) =
    false :: (List.replicate (payload xs).length false ++ false :: cuts .outside suffix) := by
  simp only [cuts, step, inside_payload]

end Scout.Charset

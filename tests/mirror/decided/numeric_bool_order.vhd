-- open (numeric): the order of `boolean` and of `bit`. Siox rejects what VHDL accepts.
-- Siox does not build: `error[E-P003]: no `<` operator for `Bool` with a right operand of type
--   `Bool``, the same for `<=` and `>`, and for `Bit`.
-- NVC reports: `boolean true false true`, `bit true false true`, ok: both are enumeration types,
--   ordered by position.
entity ordered is end;
architecture t of ordered is begin
  process
    variable f : boolean := false; variable t : boolean := true; variable o : bit := '0'; variable i : bit := '1';
  begin
    report "boolean " & boolean'image(f < t) & " " & boolean'image(t <= f) & " " & boolean'image(t > f);
    report "bit " & boolean'image(o < i) & " " & boolean'image(i <= o) & " " & boolean'image(i > o);
    wait;
  end process;
end;

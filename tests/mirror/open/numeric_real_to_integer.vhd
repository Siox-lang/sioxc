-- open (numeric): the conversion of a real to an integer.
-- Siox reports: `1.5 1 2.5 2 -1.5 -1`, `2.4 2 2.6 2 -2.6 -2`, ok: `integer(r)` drops the fraction.
-- NVC reports: `1.5 2 2.5 3 -1.5 -2`, `2.4 2 2.6 3 -2.6 -3`, ok: VHDL rounds to the nearest integer
--   (a half either way by the standard; away from zero in NVC).
entity rounded is end;
architecture t of rounded is begin
  process
    variable a : real := 1.5; variable b : real := 2.5; variable c : real := -1.5;
    variable d : real := 2.4; variable e : real := 2.6; variable f : real := -2.6;
  begin
    report "1.5 " & integer'image(integer(a)) & " 2.5 " & integer'image(integer(b)) & " -1.5 " & integer'image(integer(c));
    report "2.4 " & integer'image(integer(d)) & " 2.6 " & integer'image(integer(e)) & " -2.6 " & integer'image(integer(f));
    wait;
  end process;
end;

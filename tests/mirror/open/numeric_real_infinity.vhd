-- open (numeric): a real division by zero.
-- Siox reports: `before`, `quotient inf`, `larger than any true true`, `negative -inf`, ok.
-- NVC reports: `before`, failed: `value inf outside of REAL range -1.7976931348623157e+308 to
--   1.7976931348623157e+308 for variable Q`. In VHDL `real` is a range; infinity is outside it and
--   cannot be stored or passed on. (NVC does print `real'image(a / z)` as `inf` when nothing holds it.)
entity infinity is end;
architecture t of infinity is begin
  process
    variable z : real := 0.0; variable a : real := 1.0; variable q : real;
  begin
    report "before";
    q := a / z;
    report "quotient " & real'image(q);
    report "larger than any " & boolean'image(q > 1000000.0) & " " & boolean'image(-q < -1000000.0);
    report "negative " & real'image(-a / z);
    wait;
  end process;
end;


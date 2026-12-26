-- OPEN: a delayed write with a negative delay.
-- VHDL: an error where the assignment is made (NVC: "illegal negative delay
-- -2 ns"; reports "before", then the test has failed).
-- Siox: goes on: reports "before", "after", "at 7000000 x 0", test ok; the
-- write never shows. (A negative `await` and a negative `await ... for` do
-- fail in Siox, as in VHDL: see waits_now.)

entity negativedelay is end;
architecture t of negativedelay is
  signal x : integer := 0;
begin
  writer : process
    variable a : time := 3 ns; variable b : time := 1 ns;
  begin
    wait for 1 ns; report "before";
    x <= 1 after b - a; report "after";
    wait;
  end process;
  reader : process begin wait on x for 7 ns; report "at " & integer'image(now / 1 fs) & " x " & integer'image(x); wait; end process;
end;

-- REJECTED BY BOTH (no run to compare). Two processes of a test write one integer `let`.
-- Siox: error[E-P014]: `TwoWriters.x` is driven by 2 conflicting sources (and so for each test)
-- NVC:  analyses; at elaboration "unresolved signal X has multiple sources", every test failed
-- (the runner prints DIFFERS: Siox has no build, NVC has "== TwoWriters / -> failed" and so on).
-- With a `Logic` both accept and resolve (waits_two_writers: Resolved).
library ieee; use ieee.std_logic_1164.all;

entity twowriters is end;
architecture t of twowriters is
  signal x : integer := 0;
begin
  one : process begin wait for 1 ns; x <= 1; wait for 2 ns; x <= 3; wait; end process;
  two : process begin wait for 2 ns; x <= 2; wait; end process;
  reader : process begin for i in 0 to 2 loop wait on x; report integer'image(i) & " at " & integer'image(now / 1 fs) & " x " & integer'image(x); end loop; wait; end process;
end;

entity firstthensecond is end;
architecture t of firstthensecond is
  signal x : integer := 0;
begin
  first : process begin wait for 1 ns; x <= 1; wait; end process;
  second : process begin wait for 1 ns; x <= 2; wait; end process;
  reader : process begin wait for 1 ns; wait for 0 fs; report "x " & integer'image(x); wait; end process;
end;

entity secondthenfirst is end;
architecture t of secondthenfirst is
  signal x : integer := 0;
begin
  second : process begin wait for 1 ns; x <= 2; wait; end process;
  first : process begin wait for 1 ns; x <= 1; wait; end process;
  reader : process begin wait for 1 ns; wait for 0 fs; report "x " & integer'image(x); wait; end process;
end;

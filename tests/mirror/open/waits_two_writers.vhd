-- OPEN: two processes of a test that write the same `let`.
-- VHDL: a signal of an unresolved type (integer) with two drivers is an error
-- at elaboration (NVC: "unresolved signal X has multiple sources", every
-- integer test failed, no line reported); a std_logic is resolved over its
-- drivers ('1' against '0' is 'X', a driver at 'Z' gives way).
-- Siox: builds and runs; the write made last stands. In one delta cycle that
-- is the process later in the text, so the result depends on the order of the
-- processes (FirstThenSecond reads 2, SecondThenFirst reads 1), and a Logic
-- is not resolved (Resolved: '0' and 'Z' where VHDL has 'X' and '0').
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

library ieee; use ieee.std_logic_1164.all;

entity resolved is end;
architecture t of resolved is
  signal w : std_logic := 'Z';
begin
  a : process begin w <= 'Z'; wait for 1 ns; w <= '1'; wait for 2 ns; w <= 'Z'; wait; end process;
  b : process begin w <= 'Z'; wait for 2 ns; w <= '0'; wait for 2 ns; w <= 'Z'; wait; end process;
  reader : process begin for i in 0 to 4 loop wait for 500 ps; report "at " & integer'image(now / 1 fs) & " w " & std_logic'image(w); wait for 500 ps; end loop; wait; end process;
end;

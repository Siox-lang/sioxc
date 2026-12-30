-- REJECTED BY BOTH (no run to compare). A port connected to a signal of another width.
-- Siox: error[E-P003]: width mismatch on port `a`: the port is `unsigned<8>` but `a` is `unsigned<4>`
-- NVC:  Error: length of value 4 does not match length of target 8 for signal A   (at analysis)
-- (the runner prints "SAME (0 tests, 0 lines)": neither side builds).
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity add is port (a : in unsigned(7 downto 0); y : out unsigned(7 downto 0)); end;
architecture a of add is begin y <= a + 1; end;
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity widthmismatch is end;
architecture t of widthmismatch is
  signal a : unsigned(3 downto 0) := x"3"; signal y : unsigned(7 downto 0) := x"00";
begin
  u : entity work.add port map (a => a, y => y);
  process begin wait for 1 ns; report "y " & integer'image(to_integer(y)); wait; end process;
end;

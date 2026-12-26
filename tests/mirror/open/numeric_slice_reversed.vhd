-- open (numeric): a slice against the direction of its vector. Siox takes what VHDL rejects.
-- Siox reports: `bits 4 to 7 of 181 13`, ok: the four bits in reversed order.
-- NVC does not analyse: `range direction of slice TO does not match prefix DOWNTO`.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity reversed is end;
architecture t of reversed is begin
  process
    variable a : unsigned(7 downto 0) := x"B5"; variable r : unsigned(3 downto 0);
  begin
    r := a(4 to 7);
    report "bits 4 to 7 of 181 " & integer'image(to_integer(r));
    wait;
  end process;
end;

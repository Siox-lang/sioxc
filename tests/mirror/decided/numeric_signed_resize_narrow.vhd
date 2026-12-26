-- open (numeric): resize of a signed to fewer bits.
-- Siox reports: `-75 in 4 bits 5`, `75 in 4 bits -5`, `-3 in 4 bits -3`, ok: the low four bits.
-- NVC reports: `-75 in 4 bits -3`, `75 in 4 bits 3`, `-3 in 4 bits -3`, ok: numeric_std keeps the
--   sign bit and the rightmost three bits.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity narrowed is end;
architecture t of narrowed is begin
  process
    variable a : signed(7 downto 0) := to_signed(-75, 8); variable p : signed(7 downto 0) := to_signed(75, 8);
    variable t : signed(3 downto 0); variable f : signed(7 downto 0) := to_signed(-3, 8);
  begin
    t := resize(a, 4); report "-75 in 4 bits " & integer'image(to_integer(t));
    t := resize(p, 4); report "75 in 4 bits " & integer'image(to_integer(t));
    t := resize(f, 4); report "-3 in 4 bits " & integer'image(to_integer(t));
    wait;
  end process;
end;

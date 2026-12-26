-- open (numeric): an unsigned beside a signed without a written conversion. Siox takes what VHDL rejects.
-- Siox reports: `sum 144 of 9 bits`, `greater true`, ok (both operands become signed<9>).
-- NVC does not analyse: `no matching operator "+" [UNSIGNED, SIGNED ...]`, `no matching operator ">"
--   [UNSIGNED, SIGNED return BOOLEAN]`.
-- The owner decided that mixing signed and unsigned needs a written conversion.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity mixed is end;
architecture t of mixed is
  function len (v : signed) return integer is begin return v'length; end;
begin
  process
    variable u : unsigned(7 downto 0) := to_unsigned(200, 8); variable s : signed(7 downto 0) := to_signed(-56, 8);
  begin
    report "sum " & integer'image(to_integer(u + s)) & " of " & integer'image(len(u + s)) & " bits";
    report "greater " & boolean'image(u > s);
    wait;
  end process;
end;

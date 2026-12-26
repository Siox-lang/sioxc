-- open (numeric): the width of a product of vectors.
-- Siox reports: InExpression `8 by 8 196`, `8 by 4 196`, `lengths 8 8`, ok. Stored `before`,
--   `stored 196`, ok. `a * b` has the width of an operand and wraps.
-- NVC reports: InExpression `8 by 8 2500`, `8 by 4 2500`, `lengths 16 12`, ok. Stored `before`,
--   failed: `value length 16 does not match variable S length 8`. numeric_std's "*" has as many
--   bits as both operands together and loses nothing.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity inexpression is end;
architecture t of inexpression is
  function len (v : unsigned) return integer is begin return v'length; end;
begin
  process
    variable a : unsigned(7 downto 0) := to_unsigned(250, 8); variable b : unsigned(7 downto 0) := to_unsigned(10, 8);
    variable c : unsigned(3 downto 0) := to_unsigned(10, 4);
  begin
    report "8 by 8 " & integer'image(to_integer(a * b));
    report "8 by 4 " & integer'image(to_integer(a * c));
    report "lengths " & integer'image(len(a * b)) & " " & integer'image(len(a * c));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity stored is end;
architecture t of stored is begin
  process
    variable a : unsigned(7 downto 0) := to_unsigned(250, 8); variable b : unsigned(7 downto 0) := to_unsigned(10, 8);
    variable s : unsigned(7 downto 0);
  begin
    report "before";
    s := a * b;
    report "stored " & integer'image(to_integer(s));
    wait;
  end process;
end;

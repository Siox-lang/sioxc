-- open (numeric): a product stored in a vector as wide as both operands together.
-- Siox does not build: `error[E-P003]: cannot initialize unsigned<16> with unsigned<8> without an
--   explicit conversion` at `let w: unsigned<16> = a * b;`.
-- NVC reports: `product 2500`, ok. It is the usual way to write a multiplier in VHDL.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity widetarget is end;
architecture t of widetarget is begin
  process
    variable a : unsigned(7 downto 0) := to_unsigned(250, 8); variable b : unsigned(7 downto 0) := to_unsigned(10, 8);
    variable w : unsigned(15 downto 0);
  begin
    w := a * b;
    report "product " & integer'image(to_integer(w));
    wait;
  end process;
end;

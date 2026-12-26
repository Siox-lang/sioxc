-- open (numeric): a shift by a negative count.
-- Siox reports: ByFunction `before`, `shifted 0`, ok. ByOperator `left by -1 0`, `right by -1 0`, ok.
-- NVC reports: ByFunction `before`, failed: `value -1 outside of NATURAL range ... for parameter
--   COUNT` (shift_left). ByOperator `left by -1 90`, `right by -1 106`, ok: "sll" and "srl" of
--   numeric_std shift the other way for a negative count.
-- Siox's `<<` is neither: it gives zero.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity byfunction is end;
architecture t of byfunction is begin
  process
    variable a : unsigned(7 downto 0) := x"B5"; variable n : integer := -1; variable s : unsigned(7 downto 0);
  begin
    report "before";
    s := shift_left(a, n);
    report "shifted " & integer'image(to_integer(s));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity byoperator is end;
architecture t of byoperator is begin
  process
    variable a : unsigned(7 downto 0) := x"B5"; variable n : integer := -1; variable s : unsigned(7 downto 0);
  begin
    s := a sll n; report "left by -1 " & integer'image(to_integer(s));
    s := a srl n; report "right by -1 " & integer'image(to_integer(s));
    wait;
  end process;
end;

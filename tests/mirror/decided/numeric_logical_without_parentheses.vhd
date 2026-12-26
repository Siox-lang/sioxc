-- open (numeric): and, or, xor mixed without parentheses.
-- Siox reports: OfBool `t or f and f = true`, `t xor t and f = true`, `t or t xor t = true`.
--   OfVector `a or b and c = 206`, `a xor b and c = 198`, `a or b xor c = 219`. Siox groups
--   `and` first, then `xor`, then `or`.
-- NVC reports: OfBool false, false, false. OfVector 14, 6, 209. NVC groups from the left.
-- The standard gives these operators no order and forbids the mix without parentheses; NVC 1.23.1
-- accepts it all the same. numeric_bitwise has the same expressions with the parentheses written.
entity ofbool is end;
architecture t of ofbool is begin
  process
    variable t : boolean := true; variable f : boolean := false;
  begin
    report "t or f and f = " & boolean'image(t or f and f);
    report "t xor t and f = " & boolean'image(t xor t and f);
    report "t or t xor t = " & boolean'image(t or t xor t);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity ofvector is end;
architecture t of ofvector is begin
  process
    variable a : unsigned(7 downto 0) := x"CA"; variable b : unsigned(7 downto 0) := x"5C"; variable c : unsigned(7 downto 0) := x"0F";
  begin
    report "a or b and c = " & integer'image(to_integer(a or b and c));
    report "a xor b and c = " & integer'image(to_integer(a xor b and c));
    report "a or b xor c = " & integer'image(to_integer(a or b xor c));
    wait;
  end process;
end;

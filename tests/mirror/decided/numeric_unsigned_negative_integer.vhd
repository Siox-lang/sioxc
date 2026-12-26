-- open (numeric): a negative integer where numeric_std takes a `natural`.
-- Siox reports: Converted `before`, `converted 255`, ok. Added `before`, `added 255`, ok.
--   Compared `before`, `compared true false false`, ok. The integer is cut to the vector's bits.
-- NVC reports: `before`, then failed, in each: `value -1 outside of NATURAL range 0 to 2147483647
--   for parameter ARG` (to_unsigned), `... for parameter R` ("+" and "<" of unsigned and natural).
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity converted is end;
architecture t of converted is begin
  process
    variable n : integer := -1; variable t : unsigned(7 downto 0);
  begin
    report "before";
    t := to_unsigned(n, 8);
    report "converted " & integer'image(to_integer(t));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity added is end;
architecture t of added is begin
  process
    variable a : unsigned(7 downto 0) := to_unsigned(200, 8); variable n : integer := -201;
    variable s : unsigned(7 downto 0);
  begin
    report "before";
    s := a + n;
    report "added " & integer'image(to_integer(s));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity compared is end;
architecture t of compared is begin
  process
    variable a : unsigned(7 downto 0) := to_unsigned(200, 8); variable n : integer := -1;
  begin
    report "before";
    report "compared " & boolean'image(a < n) & " " & boolean'image(a = n) & " " & boolean'image(a > n);
    wait;
  end process;
end;

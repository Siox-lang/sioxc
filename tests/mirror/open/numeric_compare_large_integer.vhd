-- open (numeric): a vector compared with an integer it cannot hold.
-- Siox reports: OfUnsigned `200 against 300: less false equal false greater true`,
--   `200 against 456: less false equal true greater false`. OfSigned
--   `100 against 300: less false equal false greater true`,
--   `100 against 356: less false equal true greater true` (equal and greater at once),
--   `100 against -200: less false equal false greater true`. The integer is cut to 8 bits first.
-- NVC reports: less true, equal false, greater false for 300, 456 and 356; the -200 line agrees.
--   numeric_std compares the numbers.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity ofunsigned is end;
architecture t of ofunsigned is begin
  process
    variable a : unsigned(7 downto 0) := to_unsigned(200, 8); variable n : integer := 300;
  begin
    report "200 against 300: less " & boolean'image(a < n) & " equal " & boolean'image(a = n) & " greater " & boolean'image(a > n);
    n := 456;
    report "200 against 456: less " & boolean'image(a < n) & " equal " & boolean'image(a = n) & " greater " & boolean'image(a > n);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity ofsigned is end;
architecture t of ofsigned is begin
  process
    variable s : signed(7 downto 0) := to_signed(100, 8); variable n : integer := 300;
  begin
    report "100 against 300: less " & boolean'image(s < n) & " equal " & boolean'image(s = n) & " greater " & boolean'image(s > n);
    n := 356;
    report "100 against 356: less " & boolean'image(s < n) & " equal " & boolean'image(s = n) & " greater " & boolean'image(s > n);
    n := -200;
    report "100 against -200: less " & boolean'image(s < n) & " equal " & boolean'image(s = n) & " greater " & boolean'image(s > n);
    wait;
  end process;
end;

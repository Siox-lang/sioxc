-- numeric: the twin of numeric_compare_large_integer.siox.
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

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity integerontheleft is end;
architecture t of integerontheleft is
  function img (b : boolean) return string is begin return boolean'image(b); end;
begin
  process
    variable a : unsigned(7 downto 0) := to_unsigned(200, 8); variable s : signed(7 downto 0) := to_signed(-56, 8);
    variable n : integer := 456;
  begin
    report "456 against 200: " & img(n < a) & " " & img(n <= a) & " " & img(n = a) & " " & img(n /= a) & " " & img(n >= a) & " " & img(n > a);
    n := 200;
    report "200 against -56: " & img(n < s) & " " & img(n <= s) & " " & img(n = s) & " " & img(n /= s) & " " & img(n >= s) & " " & img(n > s);
    n := -56;
    report "-56 against -56: " & img(n < s) & " " & img(n <= s) & " " & img(n = s) & " " & img(n /= s) & " " & img(n >= s) & " " & img(n > s);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity below is
  port (a : in unsigned(7 downto 0); n : in integer; below : out boolean := false; same : out boolean := false);
end;
architecture a of below is begin
  below <= a < n; same <= a = n;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity indesign is end;
architecture t of indesign is
  signal a : unsigned(7 downto 0) := to_unsigned(200, 8); signal n : integer := 300;
  signal below : boolean := false; signal same : boolean := false;
begin
  u : entity work.below port map (a => a, n => n, below => below, same => same);
  process begin
    wait for 1 ns; report "200 against 300: below " & boolean'image(below) & " same " & boolean'image(same);
    n <= 456; wait for 1 ns; report "200 against 456: below " & boolean'image(below) & " same " & boolean'image(same);
    n <= 200; wait for 1 ns; report "200 against 200: below " & boolean'image(below) & " same " & boolean'image(same);
    n <= 44; wait for 1 ns; report "200 against 44: below " & boolean'image(below) & " same " & boolean'image(same);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity metavaluebesideinteger is end;
architecture t of metavaluebesideinteger is
  function img (b : boolean) return string is begin return boolean'image(b); end;
begin
  process
    variable a : unsigned(7 downto 0) := "0000X001"; variable s : signed(7 downto 0) := "1Z000000";
    variable n : integer := 300;
  begin
    report "unsigned: " & img(a < n) & " " & img(a <= n) & " " & img(a = n) & " " & img(a /= n) & " " & img(a >= n) & " " & img(a > n);
    report "signed: " & img(s < n) & " " & img(s <= n) & " " & img(s = n) & " " & img(s /= n) & " " & img(s >= n) & " " & img(s > n);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity longerthananinteger is end;
architecture t of longerthananinteger is
  function img (b : boolean) return string is begin return boolean'image(b); end;
begin
  process
    variable a : unsigned(69 downto 0) := to_unsigned(5, 70); variable s : signed(69 downto 0) := to_signed(-5, 70);
    variable n : integer := 5;
  begin
    report "5 against 5: " & img(a < n) & " " & img(a = n) & " " & img(a > n) & " / " & img(s < n) & " " & img(s = n) & " " & img(s > n);
    a := shift_left(a, 66); s := shift_left(s, 64);
    report "far above and far below: " & img(a < n) & " " & img(a = n) & " " & img(a > n) & " / " & img(s < n) & " " & img(s = n) & " " & img(s > n);
    n := -2000000000;
    report "against -2000000000: " & img(s < n) & " " & img(s = n) & " " & img(s > n);
    wait;
  end process;
end;

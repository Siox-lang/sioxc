-- "/" and "rem" of a vector and an integer in numeric_std.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;

entity ofunsigned is end;
architecture t of ofunsigned is
  function i(v : unsigned) return string is begin return " " & integer'image(to_integer(v)); end;
begin
  process
    variable u : unsigned(7 downto 0) := to_unsigned(200, 8);
    variable n : integer := 300; variable m : integer := 256; variable k : integer := 7;
  begin
    report "u" & i(u / n) & i(u / m) & i(u / k);
    report "r" & i(u rem n) & i(u rem m) & i(u rem k);
    report "n" & i(n / u) & i(m / u) & i(k / u);
    report "s" & i(k rem u);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity ofsigned is end;
architecture t of ofsigned is
  function i(v : signed) return string is begin return " " & integer'image(to_integer(v)); end;
begin
  process
    variable s : signed(7 downto 0) := to_signed(-128, 8);
    variable n : integer := 300; variable m : integer := -256; variable k : integer := 7;
  begin
    report "u" & i(s / n) & i(s / m) & i(s / k);
    report "r" & i(s rem n) & i(s rem m) & i(s rem k);
    report "n" & i(n / s) & i(m / s) & i(k / s);
    report "s" & i(n rem s) & i(m rem s) & i(k rem s);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity negativedivisor is end;
architecture t of negativedivisor is begin
  process
    variable u : unsigned(7 downto 0) := to_unsigned(200, 8); variable n : integer := -5;
  begin
    report "q " & integer'image(to_integer(u / n)); wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity negativedividend is end;
architecture t of negativedividend is begin
  process
    variable u : unsigned(7 downto 0) := to_unsigned(200, 8); variable n : integer := -5;
  begin
    report "r " & integer'image(to_integer(n rem u)); wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity divide is
  port (u : in unsigned(7 downto 0); n : in natural; q : out unsigned(7 downto 0); r : out unsigned(7 downto 0));
end;
architecture a of divide is begin q <= u / n; r <= u rem n; end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity inhardware is end;
architecture t of inhardware is
  signal u : unsigned(7 downto 0) := to_unsigned(200, 8); signal n : natural := 300;
  signal q, r : unsigned(7 downto 0);
  function i(v : unsigned) return string is begin return " " & integer'image(to_integer(v)); end;
begin
  d : entity work.divide port map (u => u, n => n, q => q, r => r);
  process begin
    wait for 1 ns; report "a" & i(q) & i(r);
    n <= 256; wait for 1 ns; report "b" & i(q) & i(r);
    n <= 199; wait for 1 ns; report "c" & i(q) & i(r);
    wait;
  end process;
end;

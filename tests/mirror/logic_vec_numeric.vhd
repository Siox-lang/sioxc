-- The twin of logic_vec_numeric.siox: numeric_std numbers that hold metavalues. NVC warns at
-- each metavalue in a comparison or in arithmetic; the warnings are not compared.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
package logic_vec_numeric_p is
  type vals_t is array (0 to 8) of std_logic;
  constant VALS : vals_t := ('U', 'X', '0', '1', 'Z', 'W', 'L', 'H', '-');
  function img (s : std_ulogic) return string;
  function img (b : boolean) return string;
  function img (i : integer) return string;
  -- the elements from the left, a space between
  function els (v : std_logic_vector) return string;
  function els (v : unsigned) return string;
  function els (v : signed) return string;
end package;
package body logic_vec_numeric_p is
  function img (s : std_ulogic) return string is begin return std_ulogic'image(s); end;
  function img (b : boolean) return string is begin return boolean'image(b); end;
  function img (i : integer) return string is begin return integer'image(i); end;
  function els (v : std_logic_vector) return string is
    alias x : std_logic_vector(1 to v'length) is v;
  begin
    if v'length = 1 then return img(x(1)); end if;
    return img(x(1)) & " " & els(x(2 to v'length));
  end;
  function els (v : unsigned) return string is begin return els(std_logic_vector(v)); end;
  function els (v : signed) return string is begin return els(std_logic_vector(v)); end;
end package body;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity adder is port (a, b : in unsigned(3 downto 0); sum : out unsigned(3 downto 0); same : out boolean); end;
architecture x of adder is begin
  sum <= a + b;
  same <= a = b;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity counter is port (clk, rst : in std_logic; n : out unsigned(3 downto 0)); end;
architecture x of counter is
  signal r : unsigned(3 downto 0) := "XXXX";
begin
  process (clk) begin
    if rising_edge(clk) then
      if rst = '1' then r <= "0000"; else r <= r + 1; end if;
    end if;
  end process;
  n <= r;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity chooser is port (sel : in unsigned(1 downto 0); a, b : in std_logic; y : out std_logic); end;
architecture x of chooser is begin y <= a when sel = "01" else b; end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_numeric_p.all;
entity comparedvectors is end;
architecture t of comparedvectors is
begin
  process
    variable c : unsigned(3 downto 0) := "0101";
    variable a : unsigned(3 downto 0);
  begin
    for k in 0 to 8 loop
      a := "0101";
      a(1) := VALS(k);
      report img(VALS(k)) & ": eq " & img(a = c) & " ne " & img(a /= c) & " lt " & img(a < c) & " le " & img(a <= c)
        & " gt " & img(a > c) & " ge " & img(a >= c) & " itself " & img(a = a);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_numeric_p.all;
entity comparedwithinteger is end;
architecture t of comparedwithinteger is
begin
  process
    variable a : unsigned(3 downto 0);
  begin
    for k in 0 to 8 loop
      a := "0101";
      a(1) := VALS(k);
      report img(VALS(k)) & ": eq 5 " & img(a = 5) & " ne 5 " & img(a /= 5) & " lt 6 " & img(a < 6) & " gt 4 " & img(a > 4);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_numeric_p.all;
entity sumwithmetavalue is end;
architecture t of sumwithmetavalue is
begin
  process
    variable c : unsigned(3 downto 0) := "0011";
    variable a, s, d, i : unsigned(3 downto 0);
  begin
    for k in 0 to 8 loop
      a := "0101";
      a(3) := VALS(k);
      s := a + c;
      d := c - a;
      i := a + 1;
      report img(VALS(k)) & ": sum " & els(s) & " difference " & els(d) & " next " & els(i);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_numeric_p.all;
entity productwithmetavalue is end;
architecture t of productwithmetavalue is
begin
  process
    variable c : unsigned(3 downto 0) := "0011";
    variable a, p, q, r : unsigned(3 downto 0);
  begin
    for k in 0 to 8 loop
      a := "0101";
      a(3) := VALS(k);
      p := resize(a * c, 4);
      q := a / c;
      r := a rem c;
      report img(VALS(k)) & ": product " & els(p) & " quotient " & els(q) & " rest " & els(r);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_numeric_p.all;
entity signedwithmetavalue is end;
architecture t of signedwithmetavalue is
begin
  process
    variable g, n, s : signed(3 downto 0);
  begin
    for k in 0 to 8 loop
      g := "1101";
      g(0) := VALS(k);
      n := -g;
      s := g + g;
      report img(VALS(k)) & ": negated " & els(n) & " doubled " & els(s) & " negative " & img(g < 0) & " not negative " & img(g >= 0);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_numeric_p.all;
entity weaknumbers is end;
architecture t of weaknumbers is
begin
  process
    variable a : unsigned(3 downto 0) := "0H0L";
    variable b : unsigned(3 downto 0) := "LLHH";
    variable g : signed(3 downto 0) := "HH0L";
    variable s : unsigned(3 downto 0);
  begin
    report "values " & img(to_integer(a)) & " " & img(to_integer(b)) & " " & img(to_integer(g));
    s := a + b;
    report "sum " & els(s) & " is " & img(to_integer(s));
    report "equal to 4 " & img(a = 4) & " to itself " & img(a = a) & " to ""0100"" " & img(a = "0100");
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_numeric_p.all;
entity adderwithunknown is end;
architecture t of adderwithunknown is
  signal a : unsigned(3 downto 0) := "0001"; signal b : unsigned(3 downto 0) := "0010"; signal sum : unsigned(3 downto 0) := "0000"; signal same : boolean := false;
begin
  u : entity work.adder port map (a => a, b => b, sum => sum, same => same);
  process begin
    wait for 1 ns; report "clean: " & els(sum) & " same " & img(same);
    a(0) <= 'X'; wait for 0 fs; report "'X' written, a delta later: " & els(sum);
    wait for 0 fs; report "two later: " & els(sum) & " same " & img(same);
    b <= "000X"; wait for 1 ns; report "both ""000X"": " & els(sum) & " same " & img(same);
    a <= "0010"; b <= "00H0"; wait for 1 ns; report "weak: " & els(sum) & " same " & img(same);
    b <= "Z010"; wait for 1 ns; report "a 'Z': " & els(sum) & " same " & img(same);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_numeric_p.all;
entity counterfromunknown is end;
architecture t of counterfromunknown is
  signal clk : std_logic := '0'; signal rst : std_logic := '0'; signal n : unsigned(3 downto 0) := "0000";
begin
  u : entity work.counter port map (clk => clk, rst => rst, n => n);
  process begin
    wait for 1 ns; report "before a clock: " & els(n);
    clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns; report "clocked: " & els(n);
    clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns; report "clocked: " & els(n);
    rst <= '1'; clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns; report "reset: " & els(n);
    rst <= '0'; clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns; report "counts: " & els(n);
    rst <= 'X'; clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns; report "reset 'X', counts on: " & els(n);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_numeric_p.all;
entity chosenbyunknown is end;
architecture t of chosenbyunknown is
  signal sel : unsigned(1 downto 0) := "01"; signal a : std_logic := '1'; signal b : std_logic := '0'; signal y : std_logic := 'Z';
begin
  u : entity work.chooser port map (sel => sel, a => a, b => b, y => y);
  process begin
    wait for 1 ns; report "select ""01"": " & img(y);
    sel <= "0X"; wait for 1 ns; report "select ""0X"": " & img(y);
    sel <= "0H"; wait for 1 ns; report "select ""0H"": " & img(y);
    sel <= "Z1"; wait for 1 ns; report "select ""Z1"": " & img(y);
    sel <= "L1"; wait for 1 ns; report "select ""L1"": " & img(y);
    sel <= "-1"; wait for 1 ns; report "select ""-1"": " & img(y);
    wait;
  end process;
end;

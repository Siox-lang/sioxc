library ieee; use ieee.std_logic_1164.all;
entity split is
  port (k : in bit; up : in std_logic_vector(0 to 3); down : in std_logic_vector(3 downto 0);
        a : out std_logic; b : out std_logic_vector(0 to 2);
        c : out std_logic; d : out std_logic_vector(2 downto 0);
        e : out std_logic_vector(1 downto 0); f : out std_logic_vector(0 to 1);
        g : out std_logic; h : out std_logic_vector(0 to 2));
end entity;
architecture rtl of split is begin
  (a, b) <= up;
  (c, d) <= down;
  (e, f) <= up;
  process (k) begin
    if rising_edge(k) then (g, h) <= up; end if;
  end process;
end architecture;

library ieee; use ieee.std_logic_1164.all;
entity signals is end entity;
architecture test of signals is
  signal k : bit := '0';
  signal up : std_logic_vector(0 to 3) := "10ZX"; signal down : std_logic_vector(3 downto 0) := "10ZX";
  signal a, c, g : std_logic; signal b, h : std_logic_vector(0 to 2); signal d : std_logic_vector(2 downto 0);
  signal e : std_logic_vector(1 downto 0); signal f : std_logic_vector(0 to 1);
begin
  s : entity work.split port map (k, up, down, a, b, c, d, e, f, g, h);
  process begin
    wait for 1 ns;
    report "up " & std_logic'image(a) & " " & to_string(b) & " down " & std_logic'image(c) & " " & to_string(d);
    report "two " & to_string(e) & " " & to_string(f) & " clocked " & std_logic'image(g) & " " & to_string(h);
    k <= '1';
    wait for 1 ns;
    report "clocked " & std_logic'image(g) & " " & to_string(h);
    up <= "LH-W";
    wait for 1 ns;
    report "up " & std_logic'image(a) & " " & to_string(b) & " two " & to_string(e) & " " & to_string(f)
      & " clocked " & std_logic'image(g) & " " & to_string(h);
    wait;
  end process;
end architecture;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity numbers is
  port (up : in unsigned(0 to 3); down : in unsigned(3 downto 0); a, b : out std_logic);
end entity;
architecture rtl of numbers is
  signal r, s : unsigned(2 downto 0);
begin
  (a, r) <= up;
  (b, s) <= down;
end architecture;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity vectors is end entity;
architecture test of vectors is
  signal up : unsigned(0 to 3) := "1000"; signal down : unsigned(3 downto 0) := "1000"; signal a, b : std_logic;
begin
  n : entity work.numbers port map (up, down, a, b);
  process begin
    wait for 1 ns;
    report std_logic'image(a) & " " & std_logic'image(b);
    up <= "0111"; down <= "0111";
    wait for 1 ns;
    report std_logic'image(a) & " " & std_logic'image(b);
    wait;
  end process;
end architecture;

library ieee; use ieee.std_logic_1164.all;
entity variables is end entity;
architecture test of variables is begin
  p : process
    variable up : std_logic_vector(0 to 3) := "10ZX";
    variable a, b : std_logic; variable c : std_logic_vector(0 to 1);
  begin
    (a, b, c) := up;
    report std_logic'image(a) & " " & std_logic'image(b) & " " & to_string(c);
    (a, b) := std_logic_vector'(b & a);
    report std_logic'image(a) & " " & std_logic'image(b);
    wait;
  end process;
end architecture;

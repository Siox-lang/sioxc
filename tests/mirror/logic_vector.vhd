library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity bits is
  port (k : in bit; u : in unsigned(3 downto 0); s : in signed(3 downto 0);
        up : out std_logic_vector(0 to 3); down : out std_logic_vector(3 downto 0);
        n : out unsigned(3 downto 0); r : out std_logic_vector(0 to 3));
end entity;
architecture rtl of bits is
  signal own : std_logic_vector(0 to 3);
begin
  own <= std_logic_vector(u);
  up <= own;
  down <= std_logic_vector(s);
  n <= unsigned(own);
  process (k) begin
    if rising_edge(k) then r <= std_logic_vector(u + 1); end if;
  end process;
end architecture;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity signals is end entity;
architecture test of signals is
  signal k : bit := '0'; signal u : unsigned(3 downto 0); signal s : signed(3 downto 0);
  signal up, r : std_logic_vector(0 to 3); signal down : std_logic_vector(3 downto 0);
  signal n : unsigned(3 downto 0);
begin
  b : entity work.bits port map (k, u, s, up, down, n, r);
  process begin
    wait for 1 ns;
    report to_string(up) & " " & to_string(down) & " " & to_string(n) & " " & to_string(r);
    u <= "1001"; s <= to_signed(-3, 4); k <= '1';
    wait for 1 ns;
    report to_string(up) & " " & to_string(down) & " " & to_string(n) & " " & to_string(r)
      & " " & std_logic'image(up(0)) & " " & std_logic'image(down(0));
    u <= "1X0Z"; s <= "LH-W"; k <= '0';
    wait for 1 ns;
    report to_string(up) & " " & to_string(down) & " " & to_string(n) & " " & to_string(r);
    wait;
  end process;
end architecture;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity variables is end entity;
architecture test of variables is begin
  p : process
    variable u : unsigned(0 to 3) := "10ZX"; variable v : std_logic_vector(3 downto 0) := std_logic_vector(u);
    variable w : std_logic_vector(0 to 3);
  begin
    report to_string(v) & " " & std_logic'image(v(3)) & " " & std_logic'image(v(0));
    w := std_logic_vector(unsigned(v));
    report to_string(w) & " " & std_logic'image(w(0)) & " " & std_logic'image(w(3));
    w := std_logic_vector(to_signed(-6, 4));
    report to_string(w);
    wait;
  end process;
end architecture;

library ieee; use ieee.std_logic_1164.all;
entity literals is end entity;
architecture test of literals is
  signal s : std_logic_vector(0 to 7) := x"8F"; signal b : bit_vector(0 to 3) := x"6";
begin
  p : process
    variable v : std_logic_vector(0 to 3) := x"A"; variable w : std_logic_vector(0 to 8);
  begin
    w := v & "0Z01" & '1'; report to_string(s) & " " & to_string(v) & " " & to_string(w);
    s <= x"3" & v; wait for 1 ns;
    report to_string(s) & " " & boolean'image(s = x"3A") & " " & boolean'image(s = x"3B");
    v := to_stdlogicvector(b); report to_string(v) & " " & boolean'image(v = x"6");
    v := "1HXZ"; b <= to_bitvector(v); wait for 1 ns; report to_string(b);
    v := "0L1W"; b <= to_bitvector(v); wait for 1 ns; report to_string(b);
    wait;
  end process;
end architecture;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use ieee.fixed_pkg.all;
entity joined is end entity;
architecture test of joined is
  constant a : std_logic_vector(0 to 1) := "0Z";
  signal c : unsigned(2 downto 0) := '1' & unsigned(a);
begin
  p : process
    variable l : std_logic := 'X'; variable v : std_logic_vector(0 to 1) := "ZX";
    variable u : unsigned(2 downto 0); variable w : std_logic_vector(0 to 3);
    variable q : ufixed(1 downto -2); variable s : sfixed(1 downto -2);
  begin
    report to_string(std_logic_vector(c));
    u := l & unsigned(v); report to_string(std_logic_vector(u));
    w := "01" & v; report to_string(w);
    w := std_logic_vector(unsigned(v) & unsigned'("1W")); report to_string(w);
    q := to_ufixed(w, 1, -2);
    report to_string(to_slv(q)) & " " & std_logic'image(q(1)) & " " & std_logic'image(q(-2));
    s := to_sfixed(std_logic_vector'("1110"), 1, -2); report to_string(to_slv(s));
    wait;
  end process;
end architecture;

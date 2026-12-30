-- `(others => v)`, the value of every element.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;

entity values is end;
architecture t of values is
  type ints is array (natural range <>) of integer;
  type row is array (0 to 2) of integer;
  type rows is array (0 to 1) of row;
begin
  process
    variable a : ints(0 to 3) := (others => 7);
    variable m : ints(2 to 5) := (others => 3);
    variable v : unsigned(7 downto 0) := (others => '1');
    variable l : std_logic_vector(0 to 2) := (others => 'Z');
    variable r : rows := (others => (others => 1));
  begin
    r(1)(2) := 9;
    report "a " & integer'image(a(0)) & " " & integer'image(a(3));
    report "m " & integer'image(m(2)) & " " & integer'image(m(5));
    report "v " & integer'image(to_integer(v));
    report "l " & std_logic'image(l(0)) & " " & std_logic'image(l(2));
    report "t " & integer'image(r(0)(2)) & " " & integer'image(r(1)(0)) & " " & integer'image(r(1)(2));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
package fill is type three is array (0 to 2) of integer; end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.fill.all;
entity bank is
  port (clk : in bit; d : in std_logic; n : in integer; q : out unsigned(3 downto 0); r : out three);
end;
architecture a of bank is
  signal s : unsigned(3 downto 0) := (others => '0'); signal k : three := (others => 5);
begin
  process (clk) begin
    if clk'event and clk = '1' then s <= (others => d); k <= (others => n); end if;
  end process;
  q <= s; r <= k;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.fill.all;
entity clocked is end;
architecture t of clocked is
  signal clk : bit := '0'; signal d : std_logic := '1'; signal n : integer := 8;
  signal q : unsigned(3 downto 0); signal r : three;
begin
  b : entity work.bank port map (clk => clk, d => d, n => n, q => q, r => r);
  process begin
    wait for 1 ns;
    report "start " & std_logic'image(q(3)) & " " & std_logic'image(q(0)) & " " & integer'image(r(2));
    clk <= '1';
    wait for 0 fs; report "w1 " & std_logic'image(q(3)) & " " & integer'image(r(2));
    wait for 0 fs; report "w2 " & std_logic'image(q(3)) & " " & integer'image(r(2));
    wait for 0 fs; report "w3 " & std_logic'image(q(3)) & " " & integer'image(r(2));
    clk <= '0'; d <= 'X'; n <= 1; wait for 1 ns;
    clk <= '1'; wait for 1 ns;
    report "next " & std_logic'image(q(3)) & " " & std_logic'image(q(0)) & " " & integer'image(r(0));
    wait;
  end process;
end;

-- The twin of logic_inout_part.siox.
library ieee; use ieee.std_logic_1164.all;
entity d is port (p: inout std_logic; en, v: in std_logic; seen: out std_logic); end;
architecture a of d is begin p <= v when en = '1' else 'Z'; seen <= p; end;
library ieee; use ieee.std_logic_1164.all;
entity outer_d is port (q: inout std_logic; en, v: in std_logic; seen: out std_logic); end;
architecture a of outer_d is begin d: entity work.d port map (q, en, v, seen); end;
library ieee; use ieee.std_logic_1164.all;
entity quiet is port (p: inout std_logic; seen: out std_logic); end;
architecture a of quiet is begin seen <= p; end;
library ieee; use ieee.std_logic_1164.all;
entity reg is port (clk: in std_logic; p: inout std_logic; v: in std_logic); end;
architecture a of reg is begin process (clk) begin if rising_edge(clk) then p <= v; end if; end process; end;
library ieee; use ieee.std_logic_1164.all;
entity wide is port (p: inout std_logic_vector(1 downto 0); en: in std_logic; seen: out std_logic_vector(1 downto 0)); end;
architecture a of wide is begin p <= "10" when en = '1' else "ZZ"; seen <= p; end;
library ieee; use ieee.std_logic_1164.all;
entity w is port (clk, ea, eb, ew, m, va: in std_logic; o: out std_logic_vector(7 downto 0); sa, sb, sq: out std_logic; sw: out std_logic_vector(1 downto 0)); end;
architecture a of w is signal b: std_logic_vector(7 downto 0); begin
 one: entity work.d port map (b(1), ea, va, sa); two: entity work.outer_d port map (b(1), eb, '0', sb);
 qu: entity work.quiet port map (b(2), sq); re: entity work.reg port map (clk, b(3), va); wi: entity work.wide port map (b(5 downto 4), ew, sw);
 b(5) <= m; b(6) <= m; o <= b; end;
library ieee; use ieee.std_logic_1164.all;
entity inentity is end;
architecture a of inentity is signal clk, ea, eb, ew: std_logic := '0'; signal m: std_logic := 'Z'; signal va: std_logic := '1'; signal o: std_logic_vector(7 downto 0); signal sa, sb, sq: std_logic; signal sw: std_logic_vector(1 downto 0); begin
 u: entity work.w port map (clk, ea, eb, ew, m, va, o, sa, sb, sq, sw);
 process procedure show(s: string) is begin report s & ": " & to_string(o) & " " & std_logic'image(sa) & std_logic'image(sb) & std_logic'image(sq) & " " & to_string(sw); end; begin
 wait for 1 ns; show("none"); ea <= '1'; wait for 1 ns; show("one"); eb <= '1'; wait for 1 ns; show("both"); ea <= '0'; wait for 1 ns; show("two");
 clk <= '1'; wait for 1 ns; show("clocked"); ew <= '1'; wait for 1 ns; show("wide"); m <= '0'; wait for 1 ns; show("against"); ew <= '0'; wait for 1 ns; show("m"); m <= '1'; wait for 1 ns; show("m1"); wait; end process; end;

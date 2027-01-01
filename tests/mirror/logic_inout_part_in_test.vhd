-- The twin of logic_inout_part_in_test.siox.
library ieee; use ieee.std_logic_1164.all;
entity d is port (p: inout std_logic; en, v: in std_logic; seen: out std_logic); end;
architecture a of d is begin p <= v when en = '1' else 'Z'; seen <= p; end;
library ieee; use ieee.std_logic_1164.all;
entity o_d is port (p: out std_logic; en, v: in std_logic); end;
architecture a of o_d is begin p <= v when en = '1' else 'Z'; end;
library ieee; use ieee.std_logic_1164.all;
entity wide is port (p: inout std_logic_vector(3 downto 0); en: in std_logic); end;
architecture a of wide is begin p <= "10HL" when en = '1' else "ZZZZ"; end;
library ieee; use ieee.std_logic_1164.all;
entity partintest is end;
architecture a of partintest is signal ea, eb: std_logic := '0'; signal s, one, s1, s2, b1, b2, t1, o1: std_logic; signal tt: std_logic := 'Z'; signal b, o: std_logic_vector(3 downto 0); signal v: std_logic_vector(3 downto 0) := "ZZZZ"; begin
 a1: entity work.d port map (s, ea, '1', s1); a2: entity work.d port map (s, eb, '0', s2);
 c1: entity work.d port map (b(1), ea, '1', b1); c2: entity work.d port map (b(1), eb, '0', b2);
 w: entity work.wide port map (v, ea); e: entity work.d port map (tt, ea, '1', t1);
 x: entity work.o_d port map (o(1), ea, '1'); y: entity work.o_d port map (o(1), eb, '0'); z: entity work.o_d port map (o(2), eb, '1');
 sg: entity work.d port map (one, ea, '1', o1);
 process procedure show(n: string) is begin report n & ": " & std_logic'image(s) & " " & std_logic'image(s1) & std_logic'image(s2) & " " & to_string(b) & " " & std_logic'image(b1) & std_logic'image(b2) & " " & to_string(o) & " " & std_logic'image(tt) & std_logic'image(t1) & " " & to_string(v) & " " & std_logic'image(one) & std_logic'image(o1); end; begin
 wait for 1 ns; show("none"); ea <= '1'; wait for 1 ns; show("a"); eb <= '1'; wait for 1 ns; show("both"); tt <= '0'; v <= "0101"; wait for 1 ns; show("against"); ea <= '0'; wait for 1 ns; show("b"); wait; end process; end;

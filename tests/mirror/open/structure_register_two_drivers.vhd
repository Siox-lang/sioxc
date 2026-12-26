-- OPEN: Siox rejects its twin with E-P014 (see the .siox). NVC reports:
-- start 'U' / d1 'U' / clocked 1, Z: '1' / clocked 1, 0: 'X' / clocked 1, 1: '1' / -> ok
library ieee; use ieee.std_logic_1164.all;
entity mixed is port (clk : in bit; a : in std_logic; b : in std_logic; y : out std_logic); end;
architecture a of mixed is begin
  process (clk) begin if clk'event and clk = '1' then y <= a; end if; end process;
  y <= b;
end;

library ieee; use ieee.std_logic_1164.all;
entity processandassign is end;
architecture t of processandassign is
  signal clk : bit := '0'; signal a : std_logic := '1'; signal b : std_logic := 'Z'; signal y : std_logic := 'U';
begin
  u : entity work.mixed port map (clk => clk, a => a, b => b, y => y);
  process begin
    report "start " & std_logic'image(y);
    wait for 0 fs; report "d1 " & std_logic'image(y);
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "clocked 1, Z: " & std_logic'image(y);
    b <= '0'; wait for 0 fs; wait for 0 fs; report "clocked 1, 0: " & std_logic'image(y);
    b <= '1'; wait for 0 fs; wait for 0 fs; report "clocked 1, 1: " & std_logic'image(y);
    wait;
  end process;
end;

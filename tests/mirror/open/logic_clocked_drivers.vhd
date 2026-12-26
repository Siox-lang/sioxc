-- OPEN: the twin of logic_clocked_drivers.siox; see there for what the two report.
library ieee; use ieee.std_logic_1164.all;
entity tworegisters is port (clk, a, b : in std_logic; w : out std_logic); end;
architecture x of tworegisters is begin
  one : process (clk) begin if rising_edge(clk) then w <= a; end if; end process;
  two : process (clk) begin if rising_edge(clk) then w <= b; end if; end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity clockeddrivers is end;
architecture t of clockeddrivers is
  signal clk : std_logic := '0'; signal a : std_logic := '1'; signal b : std_logic := 'Z'; signal w : std_logic := 'Z';
begin
  u : entity work.tworegisters port map (clk => clk, a => a, b => b, w => w);
  process begin
    wait for 1 ns; report "before a clock: " & std_logic'image(w);
    clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns; report "first edge: " & std_logic'image(w);
    b <= '0'; clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns; report "both drive: " & std_logic'image(w);
    a <= 'Z'; clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns; report "b alone: " & std_logic'image(w);
    wait;
  end process;
end;

-- OPEN: the twin of logic_partial_driver.siox; see there for what the two report.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity upperhalf is port (a : in unsigned(1 downto 0); y3, y2, y1, y0 : out std_logic); end;
architecture x of upperhalf is
  signal v : unsigned(3 downto 0) := "LLLL";
begin
  upper : process (a) begin v(3 downto 2) <= a; end process;
  y3 <= v(3); y2 <= v(2); y1 <= v(1); y0 <= v(0);
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity partlydriven is end;
architecture t of partlydriven is
  signal a : unsigned(1 downto 0) := "10";
  signal y3, y2, y1, y0 : std_logic;
begin
  u : entity work.upperhalf port map (a => a, y3 => y3, y2 => y2, y1 => y1, y0 => y0);
  process begin
    wait for 1 ns; report "at 1ns " & std_logic'image(y3) & " " & std_logic'image(y2) & " " & std_logic'image(y1) & " " & std_logic'image(y0);
    wait;
  end process;
end;

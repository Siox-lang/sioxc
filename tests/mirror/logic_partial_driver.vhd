-- The twin of logic_partial_driver.siox: the elements of a vector that no process drives.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity upperhalf is port (a : in unsigned(1 downto 0); y3, y2, y1, y0 : out std_logic); end;
architecture x of upperhalf is
  signal v : unsigned(3 downto 0) := "LLLL";
begin
  upper : process (a) begin v(3 downto 2) <= a; end process;
  y3 <= v(3); y2 <= v(2); y1 <= v(1); y0 <= v(0);
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity twohalves is port (a, b : in unsigned(1 downto 0); y3, y2, y1, y0 : out std_logic); end;
architecture x of twohalves is
  signal v : unsigned(3 downto 0) := "HLHL";
begin
  upper : process (a) begin v(3 downto 2) <= a; end process;
  middle : process (b) begin v(2 downto 1) <= b; end process;
  y3 <= v(3); y2 <= v(2); y1 <= v(1); y0 <= v(0);
end;

library ieee; use ieee.std_logic_1164.all;
entity someoutputs is port (a : in std_logic; y : out std_logic_vector(0 to 3)); end;
architecture x of someoutputs is begin
  some : process (a) begin y(0) <= a; y(2) <= not a; end process;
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

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity partlyshared is end;
architecture t of partlyshared is
  signal a : unsigned(1 downto 0) := "1Z"; signal b : unsigned(1 downto 0) := "01";
  signal y3, y2, y1, y0 : std_logic;
begin
  u : entity work.twohalves port map (a => a, b => b, y3 => y3, y2 => y2, y1 => y1, y0 => y0);
  process begin
    wait for 1 ns; report "one gives way: " & std_logic'image(y3) & " " & std_logic'image(y2) & " " & std_logic'image(y1) & " " & std_logic'image(y0);
    a <= "11"; wait for 1 ns; report "'1' against '0': " & std_logic'image(y3) & " " & std_logic'image(y2) & " " & std_logic'image(y1) & " " & std_logic'image(y0);
    b <= "ZH"; wait for 1 ns; report "the other gives way: " & std_logic'image(y3) & " " & std_logic'image(y2) & " " & std_logic'image(y1) & " " & std_logic'image(y0);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity someelementsofanoutput is end;
architecture t of someelementsofanoutput is
  signal a : std_logic := '1'; signal y : std_logic_vector(0 to 3) := "ZZZZ";
begin
  u : entity work.someoutputs port map (a => a, y => y);
  process begin
    wait for 1 ns; report "at 1ns " & std_logic'image(y(0)) & " " & std_logic'image(y(1)) & " " & std_logic'image(y(2)) & " " & std_logic'image(y(3));
    a <= '0'; wait for 1 ns; report "at 2ns " & std_logic'image(y(0)) & " " & std_logic'image(y(1)) & " " & std_logic'image(y(2)) & " " & std_logic'image(y(3));
    wait;
  end process;
end;

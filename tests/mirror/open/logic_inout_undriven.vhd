-- OPEN: the twin of logic_inout_undriven.siox; see there for what the two report.
library ieee; use ieee.std_logic_1164.all;
entity pad is port (drive, en : in std_logic; pin : inout std_logic); end;
architecture x of pad is begin pin <= drive when en = '1' else 'Z'; end;

library ieee; use ieee.std_logic_1164.all;
entity listener is port (pin : inout std_logic; heard : out std_logic); end;
architecture x of listener is begin heard <= pin; end;

library ieee; use ieee.std_logic_1164.all;
entity padheard is port (da, ea : in std_logic; heard, level : out std_logic); end;
architecture x of padheard is
  signal wire : std_logic := 'Z';
begin
  a : entity work.pad port map (drive => da, en => ea, pin => wire);
  l : entity work.listener port map (pin => wire, heard => heard);
  level <= wire;
end;

library ieee; use ieee.std_logic_1164.all;
entity onlylistening is end;
architecture t of onlylistening is
  signal da : std_logic := '0'; signal ea : std_logic := '0'; signal heard : std_logic := 'Z'; signal wire : std_logic := 'Z';
begin
  u : entity work.padheard port map (da => da, ea => ea, heard => heard, level => wire);
  process begin
    wait for 1 ns; report "released: wire " & std_logic'image(wire) & " heard " & std_logic'image(heard);
    ea <= '1'; wait for 1 ns; report "driven '0': wire " & std_logic'image(wire) & " heard " & std_logic'image(heard);
    wait;
  end process;
end;

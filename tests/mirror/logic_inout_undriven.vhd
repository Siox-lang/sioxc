-- The twin of logic_inout_undriven.siox.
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

library ieee; use ieee.std_logic_1164.all;
entity wrapped is port (drive, en : in std_logic; pin : inout std_logic); end;
architecture x of wrapped is begin p : entity work.pad port map (drive => drive, en => en, pin => pin); end;

library ieee; use ieee.std_logic_1164.all;
entity built is generic (ONE : integer := 1); port (drive, en : in std_logic; pin : inout std_logic); end;
architecture x of built is begin
  g : if ONE = 1 generate pin <= drive when en = '1' else 'Z'; end generate;
end;

library ieee; use ieee.std_logic_1164.all;
entity twokinds is port (da, ea, db, eb : in std_logic; level : out std_logic); end;
architecture x of twokinds is
  signal wire : std_logic := 'Z';
begin
  a : entity work.wrapped port map (drive => da, en => ea, pin => wire);
  b : entity work.built port map (drive => db, en => eb, pin => wire);
  level <= wire;
end;

library ieee; use ieee.std_logic_1164.all;
entity handedonandgenerated is end;
architecture t of handedonandgenerated is
  signal da : std_logic := '1'; signal ea : std_logic := '0'; signal db : std_logic := '0'; signal eb : std_logic := '0'; signal wire : std_logic := 'Z';
begin
  u : entity work.twokinds port map (da => da, ea => ea, db => db, eb => eb, level => wire);
  process begin
    wait for 1 ns; report "released: " & std_logic'image(wire);
    ea <= '1'; wait for 1 ns; report "the wrapped one: " & std_logic'image(wire);
    eb <= '1'; wait for 1 ns; report "both: " & std_logic'image(wire);
    ea <= '0'; wait for 1 ns; report "the built one: " & std_logic'image(wire);
    wait;
  end process;
end;

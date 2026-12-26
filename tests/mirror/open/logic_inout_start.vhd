-- OPEN: the twin of logic_inout_start.siox; see there for what the two report.
library ieee; use ieee.std_logic_1164.all;
entity pad is port (drive, en : in std_logic; pin : inout std_logic; sensed : out std_logic); end;
architecture x of pad is begin
  pin <= drive when en = '1' else 'Z';
  sensed <= pin;
end;

library ieee; use ieee.std_logic_1164.all;
entity twopads is port (da, ea, db, eb : in std_logic; sa, level : out std_logic); end;
architecture x of twopads is
  signal wire : std_logic := 'Z';
  signal sb : std_logic := 'Z';
begin
  a : entity work.pad port map (drive => da, en => ea, pin => wire, sensed => sa);
  b : entity work.pad port map (drive => db, en => eb, pin => wire, sensed => sb);
  level <= wire;
end;

library ieee; use ieee.std_logic_1164.all;
entity pinatstart is end;
architecture t of pinatstart is
  signal da : std_logic := '1'; signal ea : std_logic := '1'; signal db : std_logic := '0'; signal eb : std_logic := '0';
  signal sa : std_logic := 'Z'; signal wire : std_logic := 'Z';
begin
  u : entity work.twopads port map (da => da, ea => ea, db => db, eb => eb, sa => sa, level => wire);
  process begin
    report "at start: wire " & std_logic'image(wire) & " a reads " & std_logic'image(sa);
    wait for 0 fs; report "a delta later: wire " & std_logic'image(wire) & " a reads " & std_logic'image(sa);
    wait for 0 fs; report "two later: wire " & std_logic'image(wire) & " a reads " & std_logic'image(sa);
    wait;
  end process;
end;

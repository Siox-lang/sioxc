-- OPEN: the twin of logic_inout_in_test.siox; see there for what the two report.
library ieee; use ieee.std_logic_1164.all;
entity pad is port (drive, en : in std_logic; pin : inout std_logic); end;
architecture x of pad is begin pin <= drive when en = '1' else 'Z'; end;

library ieee; use ieee.std_logic_1164.all;
entity wireintest is end;
architecture t of wireintest is
  signal da : std_logic := '1'; signal ea : std_logic := '0'; signal db : std_logic := '0'; signal eb : std_logic := '0';
  signal wire : std_logic := 'Z';
begin
  a : entity work.pad port map (drive => da, en => ea, pin => wire);
  b : entity work.pad port map (drive => db, en => eb, pin => wire);
  process begin
    wait for 1 ns; report "none drives: " & std_logic'image(wire);
    ea <= '1'; wait for 1 ns; report "a drives: " & std_logic'image(wire);
    eb <= '1'; wait for 1 ns; report "both drive: " & std_logic'image(wire);
    ea <= '0'; wait for 1 ns; report "b drives: " & std_logic'image(wire);
    wait;
  end process;
end;

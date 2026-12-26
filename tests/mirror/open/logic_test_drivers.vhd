-- OPEN: the twin of logic_test_drivers.siox; see there for what the two report.
library ieee; use ieee.std_logic_1164.all;
entity buf is port (a : in std_logic; y : out std_logic); end;
architecture x of buf is begin y <= a; end;

library ieee; use ieee.std_logic_1164.all;
entity tri is port (d, en : in std_logic; y : out std_logic); end;
architecture x of tri is begin y <= d when en = '1' else 'Z'; end;

library ieee; use ieee.std_logic_1164.all;
entity twotestprocesses is end;
architecture t of twotestprocesses is
  signal w : std_logic := 'Z';
begin
  one : process begin w <= 'Z'; wait for 1 ns; w <= '1'; wait for 2 ns; w <= 'Z'; wait; end process;
  two : process begin w <= 'Z'; wait for 2 ns; w <= '0'; wait for 2 ns; w <= 'L'; wait; end process;
  watch : process begin
    report "at start " & std_logic'image(w);
    wait for 1500 ps; report "one drives: " & std_logic'image(w);
    wait for 1 ns; report "both drive: " & std_logic'image(w);
    wait for 1 ns; report "two drives: " & std_logic'image(w);
    wait for 1 ns; report "weakly: " & std_logic'image(w);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity testpullup is end;
architecture t of testpullup is
  signal d : std_logic := '0'; signal en : std_logic := '0'; signal w : std_logic := 'Z';
begin
  u : entity work.tri port map (d => d, en => en, y => w);
  w <= 'H';
  process begin
    report "at start " & std_logic'image(w);
    wait for 0 fs; report "a delta later " & std_logic'image(w);
    wait for 1 ns; report "released: " & std_logic'image(w);
    en <= '1'; wait for 1 ns; report "driven low: " & std_logic'image(w);
    d <= '1'; wait for 1 ns; report "driven high: " & std_logic'image(w);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity processandoutput is end;
architecture t of processandoutput is
  signal a : std_logic := 'Z'; signal w : std_logic := 'Z';
begin
  u : entity work.buf port map (a => a, y => w);
  drive : process begin w <= 'Z'; wait for 2 ns; w <= '0'; wait for 2 ns; w <= 'Z'; wait; end process;
  watch : process begin
    wait for 1 ns; report "released " & std_logic'image(w);
    a <= '1'; wait for 2 ns; report "output '1' against the process's '0': " & std_logic'image(w);
    a <= 'Z'; wait for 1 ns; report "the process's '0' alone: " & std_logic'image(w);
    wait for 1 ns; report "released " & std_logic'image(w);
    wait;
  end process;
end;

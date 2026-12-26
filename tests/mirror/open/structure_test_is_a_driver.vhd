-- OPEN: differs (see the .siox): Siox does not resolve the drivers of a test.
library ieee; use ieee.std_logic_1164.all;
entity tri is port (en : in bit; d : in std_logic; y : out std_logic); end;
architecture a of tri is begin y <= d when en = '1' else 'Z'; end;

library ieee; use ieee.std_logic_1164.all;
entity instanceandtest is end;
architecture t of instanceandtest is
  signal en : bit := '0'; signal d : std_logic := '1'; signal net : std_logic := 'Z';
begin
  u : entity work.tri port map (en => en, d => d, y => net);
  process begin
    wait for 1 ns; report "nobody " & std_logic'image(net);
    net <= '0'; wait for 0 fs; report "the test " & std_logic'image(net);
    en <= '1'; wait for 0 fs; wait for 0 fs; report "both " & std_logic'image(net);
    net <= 'Z'; wait for 0 fs; report "the instance " & std_logic'image(net);
    en <= '0'; wait for 0 fs; wait for 0 fs; report "nobody again " & std_logic'image(net);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity twoprocesses is end;
architecture t of twoprocesses is
  signal net : std_logic := 'Z';
begin
  p1 : process begin wait for 1 ns; net <= '0'; wait for 2 ns; net <= 'Z'; wait; end process;
  p2 : process begin wait for 2 ns; net <= '1'; wait for 2 ns; net <= 'Z'; wait; end process;
  process begin
    wait for 1500 ps; report "first " & std_logic'image(net);
    wait for 1 ns; report "both " & std_logic'image(net);
    wait for 1 ns; report "second " & std_logic'image(net);
    wait for 1 ns; report "nobody " & std_logic'image(net);
    wait;
  end process;
end;

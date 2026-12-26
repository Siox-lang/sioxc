-- OPEN: the twin of logic_held_driver.siox; see there for what the two report.
library ieee; use ieee.std_logic_1164.all;
entity holder is port (d, en, other : in std_logic; w : out std_logic); end;
architecture x of holder is begin
  held : process (en, d) begin if en = '1' then w <= d; end if; end process;
  free : process (other) begin w <= other; end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity helddriver is end;
architecture t of helddriver is
  signal d : std_logic := '1'; signal en : std_logic := '0'; signal other : std_logic := 'Z'; signal w : std_logic := 'Z';
begin
  u : entity work.holder port map (d => d, en => en, other => other, w => w);
  process begin
    wait for 1 ns; report "never enabled: " & std_logic'image(w);
    en <= '1'; wait for 1 ns; report "enabled: " & std_logic'image(w);
    en <= '0'; d <= '0'; wait for 1 ns; report "disabled, holds: " & std_logic'image(w);
    other <= '0'; wait for 1 ns; report "the other drives '0': " & std_logic'image(w);
    other <= 'L'; wait for 1 ns; report "the other drives 'L': " & std_logic'image(w);
    wait;
  end process;
end;

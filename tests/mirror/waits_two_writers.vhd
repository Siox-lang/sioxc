-- The twin of waits_two_writers.siox.
library ieee; use ieee.std_logic_1164.all;

entity resolved is end;
architecture t of resolved is
  signal w : std_logic := 'Z';
begin
  a : process begin w <= 'Z'; wait for 1 ns; w <= '1'; wait for 2 ns; w <= 'Z'; wait; end process;
  b : process begin w <= 'Z'; wait for 2 ns; w <= '0'; wait for 2 ns; w <= 'Z'; wait; end process;
  reader : process begin for i in 0 to 4 loop wait for 500 ps; report "at " & integer'image(now / 1 fs) & " w " & std_logic'image(w); wait for 500 ps; end loop; wait; end process;
end;

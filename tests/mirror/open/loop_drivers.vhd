-- Two processes that assign elements of one vector, each in a loop: each is a
-- driver of the whole vector.

library ieee; use ieee.std_logic_1164.all;
entity loops is end;
architecture t of loops is
  signal b : std_logic_vector(0 to 5);
begin
  process begin for i in 0 to 3 loop b(i) <= '0'; end loop; wait; end process;
  process begin for i in 2 to 4 loop b(i) <= '1'; end loop; wait for 1 ns; report "b " & to_string(b); wait; end process;
end;

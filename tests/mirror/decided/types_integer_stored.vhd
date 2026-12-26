-- The twin of open/types_integer_stored.siox: see there what differs.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity storedlarge is end;
architecture t of storedlarge is
begin
  process
    variable n : integer := 300;
    variable u : unsigned(7 downto 0) := x"00";
  begin
    report "before";
    u := to_unsigned(n, 8);
    report "300 gives " & integer'image(to_integer(u));
    report "after";
    wait;
  end process;
end;

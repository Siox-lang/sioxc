-- OPEN: the twin of logic_order.siox; see there for what the two report.
library ieee; use ieee.std_logic_1164.all;
entity orderofvalues is end;
architecture t of orderofvalues is
  type vals_t is array (0 to 8) of std_logic;
  constant VALS : vals_t := ('U', 'X', '0', '1', 'Z', 'W', 'L', 'H', '-');
begin
  process
    variable zero : std_logic := '0';
    variable a : std_logic;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      report std_logic'image(a) & " below '0' " & boolean'image(a < zero) & " above '0' " & boolean'image(a > zero);
    end loop;
    wait;
  end process;
end;

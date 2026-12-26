-- OPEN: the twin of logic_to_bit.siox; see there for what the two report.
library ieee; use ieee.std_logic_1164.all;
entity tobit is end;
architecture t of tobit is
  type vals_t is array (0 to 8) of std_logic;
  constant VALS : vals_t := ('U', 'X', '0', '1', 'Z', 'W', 'L', 'H', '-');
begin
  process
    variable a : std_logic;
    variable b : bit;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      b := to_bit(a);
      report std_logic'image(a) & " to bit " & bit'image(b);
    end loop;
    wait;
  end process;
end;

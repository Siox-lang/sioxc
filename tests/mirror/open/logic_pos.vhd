-- OPEN: the twin of logic_pos.siox; see there for what the two report.
library ieee; use ieee.std_logic_1164.all;
entity positionnumber is end;
architecture t of positionnumber is
  type vals_t is array (0 to 8) of std_logic;
  constant VALS : vals_t := ('U', 'X', '0', '1', 'Z', 'W', 'L', 'H', '-');
begin
  process
    variable a : std_logic;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      report std_logic'image(a) & " is " & integer'image(std_logic'pos(a));
    end loop;
    wait;
  end process;
end;

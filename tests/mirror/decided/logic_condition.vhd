-- OPEN: the twin of logic_condition.siox; see there for what the two report.
library ieee; use ieee.std_logic_1164.all;
entity ascondition is end;
architecture t of ascondition is
  type vals_t is array (0 to 8) of std_logic;
  constant VALS : vals_t := ('U', 'X', '0', '1', 'Z', 'W', 'L', 'H', '-');
begin
  process
    variable s : std_logic;
    variable c : integer;
  begin
    for k in 0 to 8 loop
      s := VALS(k);
      c := 0;
      if s then c := 1; end if;
      report std_logic'image(s) & " as a condition: " & integer'image(c);
    end loop;
    wait;
  end process;
end;

-- OPEN: the twin of logic_from_bit.siox; see there for what the two report.
library ieee; use ieee.std_logic_1164.all;
entity frombit is end;
architecture t of frombit is
begin
  process
    variable b0 : bit := '0'; variable b1 : bit := '1';
    variable l0, l1 : std_logic;
  begin
    l0 := to_stdulogic(b0);
    l1 := to_stdulogic(b1);
    report bit'image(b0) & " becomes " & std_logic'image(l0);
    report bit'image(b1) & " becomes " & std_logic'image(l1);
    wait;
  end process;
end;

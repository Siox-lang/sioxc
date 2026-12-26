-- OPEN: the twin of logic_rotate_metavalue.siox; see there for what the two report.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity rotatedvector is end;
architecture t of rotatedvector is
  function i (s : std_logic) return string is begin return std_logic'image(s); end;
begin
  process
    variable v : unsigned(7 downto 0) := "01XZWLH-";
    variable s : unsigned(7 downto 0);
    variable w : unsigned(2 downto 0) := "LHL";
    variable r : unsigned(2 downto 0);
  begin
    s := rotate_left(v, 3);
    report "left 3: " & i(s(7)) & " " & i(s(6)) & " " & i(s(5)) & " " & i(s(4)) & " " & i(s(3)) & " " & i(s(2)) & " " & i(s(1)) & " " & i(s(0));
    s := rotate_right(v, 1);
    report "right 1: " & i(s(7)) & " " & i(s(6)) & " " & i(s(5)) & " " & i(s(4)) & " " & i(s(3)) & " " & i(s(2)) & " " & i(s(1)) & " " & i(s(0));
    r := rotate_left(w, 1);
    report "weak only, left 1: " & i(r(2)) & " " & i(r(1)) & " " & i(r(0));
    wait;
  end process;
end;

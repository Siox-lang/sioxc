-- The twin of logic_rotate_metavalue.siox: rotate_left and rotate_right of vectors that hold
-- metavalues and weak values.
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

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity rotator is
  port (v : in unsigned(7 downto 0); n : in integer; left : out unsigned(7 downto 0) := (others => '0'); right : out unsigned(7 downto 0) := (others => '0'));
end;
architecture a of rotator is begin
  left <= rotate_left(v, n); right <= rotate_right(v, n);
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity rotatedindesign is end;
architecture t of rotatedindesign is
  function i (s : std_logic) return string is begin return std_logic'image(s); end;
  signal v : unsigned(7 downto 0) := "01XZWLH-"; signal n : integer := 3;
  signal left : unsigned(7 downto 0) := (others => '0'); signal right : unsigned(7 downto 0) := (others => '0');
begin
  u : entity work.rotator port map (v => v, n => n, left => left, right => right);
  process
    variable w : unsigned(69 downto 0) := to_unsigned(1, 70);
    variable t : unsigned(69 downto 0);
  begin
    wait for 1 ns; report "by 3: " & i(left(7)) & " " & i(left(6)) & " " & i(left(1)) & " " & i(left(0)) & " / " & i(right(7)) & " " & i(right(6)) & " " & i(right(1)) & " " & i(right(0));
    n <= 0; wait for 1 ns; report "by 0: " & i(left(7)) & " " & i(left(6)) & " " & i(left(1)) & " " & i(left(0)) & " / " & i(right(7)) & " " & i(right(6)) & " " & i(right(1)) & " " & i(right(0));
    n <= 11; wait for 1 ns; report "by 11: " & i(left(7)) & " " & i(left(6)) & " " & i(left(1)) & " " & i(left(0)) & " / " & i(right(7)) & " " & i(right(6)) & " " & i(right(1)) & " " & i(right(0));
    w(1) := 'Z';
    t := rotate_left(w, 69);
    report "long, left 69: " & i(t(69)) & " " & i(t(68)) & " " & i(t(1)) & " " & i(t(0));
    t := rotate_right(w, 2);
    report "long, right 2: " & i(t(69)) & " " & i(t(68)) & " " & i(t(1)) & " " & i(t(0));
    wait;
  end process;
end;

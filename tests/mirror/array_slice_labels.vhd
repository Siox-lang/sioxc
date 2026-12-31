-- A slice keeps the labels of its prefix.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
package labels is
  type ints is array (integer range <>) of integer;
  procedure show (name : string; x : ints);
  procedure show_bits (x : unsigned);
  function second (x : ints; i : integer) return integer;
end;
package body labels is
  procedure show (name : string; x : ints) is begin
    report name & " " & integer'image(x'left) & " " & integer'image(x'right) & " " & integer'image(x'low) & " "
      & integer'image(x'high) & " " & integer'image(x(x'left));
  end;
  procedure show_bits (x : unsigned) is begin
    report "bits " & integer'image(x'left) & " " & integer'image(x'right) & " " & std_logic'image(x(x'left)) & " "
      & std_logic'image(x(x'right));
  end;
  function second (x : ints; i : integer) return integer is begin return x(i); end;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.labels.all;
entity reads is end;
architecture t of reads is begin
  process
    variable v : ints(0 to 4) := (10, 11, 12, 13, 14); variable d : ints(4 downto 0) := (24, 23, 22, 21, 20);
    variable u : unsigned(7 downto 0) := "10100101"; variable w : unsigned(0 to 7) := "10100101"; variable i : integer := 2;
  begin
    report "up " & integer'image(v(1 to 3)(1)) & " " & integer'image(v(1 to 3)(3)) & " " & integer'image(v(1 to 3)(i));
    report "down " & integer'image(d(3 downto 1)(3)) & " " & integer'image(d(3 downto 1)(1)) & " " & integer'image(d(3 downto 1)(i));
    report "chain " & integer'image(v(0 to 4)(1 to 3)(2)) & " " & integer'image(v(0 to 4)(1 to 3)(2 to 3)(i + 1));
    report "bits " & std_logic'image(u(7 downto 4)(7)) & " " & std_logic'image(u(7 downto 4)(4)) & " " & std_logic'image(u(7 downto 2)(i));
    report "up bits " & std_logic'image(w(1 to 5)(1)) & " " & std_logic'image(w(1 to 5)(5)) & " " & std_logic'image(w(1 to 5)(i));
    report "of bits " & integer'image(to_integer(u(7 downto 2)(5 downto 2))) & " " & std_logic'image(u(7 downto 2)(5 downto 2)(2));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.labels.all;
entity writes is end;
architecture t of writes is begin
  process
    variable v : ints(0 to 4) := (10, 11, 12, 13, 14); variable u : unsigned(7 downto 0) := x"00"; variable i : integer := 2;
  begin
    v(1 to 3)(1) := 91; v(1 to 3)(i) := 92; v(0 to 3)(2 to 3)(3) := 93;
    report "v " & integer'image(v(0)) & " " & integer'image(v(1)) & " " & integer'image(v(2)) & " " & integer'image(v(3)) & " " & integer'image(v(4));
    u(7 downto 4)(4) := '1'; u(7 downto 1)(i) := '1'; u(7 downto 2)(7 downto 6) := "11";
    report "u " & integer'image(to_integer(u));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.labels.all;
entity places is end;
architecture t of places is begin
  process
    variable v : ints(0 to 4) := (10, 11, 12, 13, 14); variable d : ints(4 downto 0) := (24, 23, 22, 21, 20);
    variable u : unsigned(7 downto 0) := "10100101"; variable s : ints(0 to 2) := v(1 to 3); variable r : ints(7 downto 5) := v(1 to 3);
  begin
    report "s " & integer'image(s'left) & " " & integer'image(s'right) & " " & integer'image(s(0)) & " " & integer'image(s(2));
    report "t " & integer'image(r'left) & " " & integer'image(r'right) & " " & integer'image(r(7)) & " " & integer'image(r(5));
    show("whole", v); show("part", v(1 to 3)); show("down", d(3 downto 1)); show("own", s); show("of own", s(1 to 2));
    show_bits(u); show_bits(u(6 downto 3));
    report "at " & integer'image(second(v(1 to 3), 1)) & " " & integer'image(second(d(3 downto 1), 3));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.labels.all;
entity pick is
  port (i : in integer; v : in ints(0 to 4); u : in unsigned(7 downto 0); a : out integer; b : out std_logic; c : out ints(0 to 1));
end;
architecture a of pick is begin
  process (all) begin a <= v(1 to 3)(i); end process;
  process (all) begin b <= u(7 downto 2)(5 downto 2)(i); end process;
  c <= v(1 to 3)(2 to 3);
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.labels.all;
entity hardware is end;
architecture t of hardware is
  signal i : integer := 2; signal v : ints(0 to 4) := (10, 11, 12, 13, 14); signal u : unsigned(7 downto 0) := "10100101";
  signal a : integer; signal b : std_logic; signal c : ints(0 to 1);
begin
  p : entity work.pick port map (i => i, v => v, u => u, a => a, b => b, c => c);
  process begin
    wait for 1 ns; report "two " & integer'image(a) & " " & std_logic'image(b) & " " & integer'image(c(0)) & " " & integer'image(c(1));
    i <= 3; wait for 1 ns; report "three " & integer'image(a) & " " & std_logic'image(b);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.labels.all;
entity pastread is end;
architecture t of pastread is begin
  process variable v : ints(0 to 4) := (10, 11, 12, 13, 14); variable i : integer := 1; begin
    report "one " & integer'image(v(1 to 3)(i));
    i := 0; report "none " & integer'image(v(1 to 3)(i));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.labels.all;
entity pastwrite is end;
architecture t of pastwrite is begin
  process variable v : ints(0 to 4) := (10, 11, 12, 13, 14); variable i : integer := 3; begin
    v(1 to 3)(i) := 1; report "one " & integer'image(v(3));
    i := 4; v(1 to 3)(i) := 1; report "none " & integer'image(v(4));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.labels.all;
entity pastparameter is end;
architecture t of pastparameter is begin
  process variable v : ints(0 to 4) := (10, 11, 12, 13, 14); variable i : integer := 1; begin
    report "one " & integer'image(second(v(1 to 3), i));
    i := 0; report "none " & integer'image(second(v(1 to 3), i));
    wait;
  end process;
end;

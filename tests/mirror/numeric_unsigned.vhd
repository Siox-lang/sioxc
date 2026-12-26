-- numeric: the twin of numeric_unsigned.siox.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity wrap is end;
architecture t of wrap is begin
  process
    variable a : unsigned(7 downto 0) := to_unsigned(250, 8); variable b : unsigned(7 downto 0) := to_unsigned(10, 8);
    variable s : unsigned(7 downto 0);
    variable x : unsigned(8 downto 0); variable y : unsigned(8 downto 0);
  begin
    s := a + b; report "add " & integer'image(to_integer(s));
    s := b - a; report "sub " & integer'image(to_integer(s));
    report "in an expression " & integer'image(to_integer(a + b)) & " " & integer'image(to_integer(b - a));
    x := resize(a, 9) + resize(b, 9); report "sum, widened first " & integer'image(to_integer(x));
    y := resize(a + b, 9); report "sum, widened after " & integer'image(to_integer(y));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity widths is end;
architecture t of widths is
  function len (v : unsigned) return integer is begin return v'length; end;
begin
  process
    variable a : unsigned(7 downto 0) := to_unsigned(250, 8); variable c : unsigned(3 downto 0) := to_unsigned(10, 4);
    variable s : unsigned(7 downto 0);
  begin
    s := a + c; report "wide + narrow " & integer'image(to_integer(s));
    s := c + a; report "narrow + wide " & integer'image(to_integer(s));
    s := a - c; report "wide - narrow " & integer'image(to_integer(s));
    s := c - a; report "narrow - wide " & integer'image(to_integer(s));
    report "compare " & boolean'image(a > c) & " " & boolean'image(c < a) & " " & boolean'image(a = c) & " " & boolean'image(a /= c);
    c := to_unsigned(15, 4); a := to_unsigned(15, 8);
    report "equal numbers " & boolean'image(a = c) & " " & boolean'image(a <= c) & " " & boolean'image(a < c);
    report "lengths " & integer'image(len(a + c)) & " " & integer'image(len(c + a));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity withint is end;
architecture t of withint is begin
  process
    variable a : unsigned(7 downto 0) := to_unsigned(250, 8); variable n : integer := 100;
    variable s : unsigned(7 downto 0);
  begin
    report "plus a literal " & integer'image(to_integer(a + 10));
    s := a + 10; report "stored " & integer'image(to_integer(s));
    s := a - 251; report "minus a literal " & integer'image(to_integer(s));
    s := a + n; report "plus an integer " & integer'image(to_integer(s));
    s := n + a; report "an integer plus " & integer'image(to_integer(s));
    report "compare with a literal " & boolean'image(a = 250) & " " & boolean'image(a < 251) & " " & boolean'image(a > 250);
    n := 250;
    report "compare with an integer " & boolean'image(a = n) & " " & boolean'image(a >= n) & " " & boolean'image(a < n);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity shift is end;
architecture t of shift is begin
  process
    variable a : unsigned(7 downto 0) := x"B5"; variable n : integer := 3;
    variable s : unsigned(7 downto 0);
  begin
    s := shift_left(a, 1); report "left 1 " & integer'image(to_integer(s));
    s := shift_left(a, n); report "left 3 " & integer'image(to_integer(s));
    s := shift_right(a, n); report "right 3 " & integer'image(to_integer(s));
    n := 7; s := shift_left(a, n); report "left 7 " & integer'image(to_integer(s));
    s := shift_right(a, n); report "right 7 " & integer'image(to_integer(s));
    n := 8; s := shift_left(a, n); report "left 8 " & integer'image(to_integer(s));
    s := shift_right(a, n); report "right 8 " & integer'image(to_integer(s));
    n := 100; s := shift_left(a, n); report "left 100 " & integer'image(to_integer(s));
    s := shift_right(a, n); report "right 100 " & integer'image(to_integer(s));
    n := 0; s := shift_left(a, n); report "left 0 " & integer'image(to_integer(s));
    report "rotate " & integer'image(to_integer(rotate_left(a, 3))) & " " & integer'image(to_integer(rotate_right(a, 3)));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity resized is end;
architecture t of resized is begin
  process
    variable a : unsigned(7 downto 0) := x"B5";
    variable up : unsigned(11 downto 0); variable down : unsigned(3 downto 0);
    variable same : unsigned(7 downto 0); variable one : unsigned(0 downto 0);
  begin
    up := resize(a, 12); report "wider " & integer'image(to_integer(up));
    down := resize(a, 4); report "narrower " & integer'image(to_integer(down));
    same := resize(a, 8); report "as wide " & integer'image(to_integer(same));
    one := resize(a, 1); report "one bit " & integer'image(to_integer(one));
    up := resize(down, 12); report "down and up " & integer'image(to_integer(up));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity slice is end;
architecture t of slice is begin
  process
    variable a : unsigned(7 downto 0) := x"B5";
    variable hi : unsigned(3 downto 0); variable lo : unsigned(3 downto 0);
    variable j : unsigned(7 downto 0); variable k : unsigned(11 downto 0); variable m : unsigned(2 downto 0);
    variable i : integer := 6;
  begin
    hi := a(7 downto 4); lo := a(3 downto 0);
    report "high " & integer'image(to_integer(hi)) & " low " & integer'image(to_integer(lo));
    report "bits " & std_logic'image(a(7)) & " " & std_logic'image(a(6)) & " " & std_logic'image(a(1)) & " " & std_logic'image(a(0));
    report "left " & integer'image(a'left) & " right " & integer'image(a'right) & " length " & integer'image(a'length);
    j := lo & hi; report "swapped " & integer'image(to_integer(j));
    k := a & lo; report "joined " & integer'image(to_integer(k));
    m := a(5 downto 3); report "middle " & integer'image(to_integer(m));
    a(3 downto 0) := x"A"; report "slice written " & integer'image(to_integer(a));
    a(7) := '0'; report "bit written " & integer'image(to_integer(a));
    a(i) := '1'; report "bit " & integer'image(i) & " written " & integer'image(to_integer(a));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity ascend is end;
architecture t of ascend is begin
  process
    variable x : unsigned(0 to 7) := x"80";
    variable t : unsigned(0 to 3);
  begin
    report "x " & integer'image(to_integer(x)) & " left " & integer'image(x'left) & " right " & integer'image(x'right);
    report "bits " & std_logic'image(x(0)) & " " & std_logic'image(x(7));
    t := x(0 to 3); report "first four " & integer'image(to_integer(t));
    x(4 to 7) := x"5"; report "last four written " & integer'image(to_integer(x));
    x(1) := '1'; report "bit 1 written " & integer'image(to_integer(x));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity toint is end;
architecture t of toint is begin
  process
    variable a : unsigned(7 downto 0) := to_unsigned(200, 8); variable n : integer := to_integer(a);
    variable f : unsigned(7 downto 0); variable w : unsigned(30 downto 0) := (others => '1');
  begin
    report "as integer " & integer'image(n + 100);
    n := 77; f := to_unsigned(n, 8); report "fits " & integer'image(to_integer(f));
    n := 300; f := to_unsigned(n, 8); report "too large " & integer'image(to_integer(f));
    n := 256; f := to_unsigned(n, 8); report "one too large " & integer'image(to_integer(f));
    report "31 bits " & integer'image(to_integer(w));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity divide is end;
architecture t of divide is begin
  process
    variable a : unsigned(7 downto 0) := to_unsigned(200, 8); variable b : unsigned(7 downto 0) := to_unsigned(7, 8);
    variable c : unsigned(3 downto 0) := to_unsigned(3, 4);
  begin
    report "div " & integer'image(to_integer(a / b)) & " rem " & integer'image(to_integer(a rem b)) & " mod " & integer'image(to_integer(a mod b));
    report "by a narrower " & integer'image(to_integer(a / c)) & " " & integer'image(to_integer(a rem c));
    report "by a literal " & integer'image(to_integer(a / 9)) & " " & integer'image(to_integer(a rem 9));
    report "smaller by larger " & integer'image(to_integer(b / a)) & " " & integer'image(to_integer(b rem a));
    report "minimum " & integer'image(to_integer(minimum(a, b))) & " maximum " & integer'image(to_integer(maximum(a, b)));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity rollover is end;
architecture t of rollover is
  signal c : unsigned(1 downto 0) := to_unsigned(2, 2);
  signal seen : unsigned(1 downto 0) := to_unsigned(0, 2);
begin
  process begin wait for 1 ns; seen <= c; wait; end process;
  process begin
    for i in 0 to 2 loop
      c <= c + 1; report "written " & integer'image(to_integer(c));
      wait for 0 fs; report "a delta later " & integer'image(to_integer(c));
    end loop;
    wait for 1 ns; report "the other process saw " & integer'image(to_integer(seen));
    wait;
  end process;
end;

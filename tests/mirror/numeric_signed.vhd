-- numeric: the twin of numeric_signed.siox.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity wrap is end;
architecture t of wrap is begin
  process
    variable a : signed(7 downto 0) := to_signed(100, 8); variable b : signed(7 downto 0) := to_signed(100, 8);
    variable c : signed(7 downto 0) := to_signed(-100, 8);
    variable s : signed(7 downto 0); variable w : signed(7 downto 0) := x"FF";
  begin
    s := a + b; report "add " & integer'image(to_integer(s));
    s := c - a; report "sub " & integer'image(to_integer(s));
    report "in an expression " & integer'image(to_integer(a + b)) & " " & integer'image(to_integer(c - a));
    s := a + c; report "to zero " & integer'image(to_integer(s));
    report "as integer " & integer'image(to_integer(c)) & " " & integer'image(to_integer(a) - 200);
    report "all ones " & integer'image(to_integer(w));
    w := w + 1; report "plus one " & integer'image(to_integer(w));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity negate is end;
architecture t of negate is begin
  process
    variable c : signed(7 downto 0) := to_signed(-100, 8); variable m : signed(7 downto 0) := to_signed(-128, 8);
    variable s : signed(7 downto 0);
  begin
    s := -c; report "negated " & integer'image(to_integer(s));
    s := -m; report "most negative negated " & integer'image(to_integer(s));
    s := abs(m); report "abs of most negative " & integer'image(to_integer(s));
    s := abs(c); report "abs " & integer'image(to_integer(s));
    s := m - 1; report "most negative minus 1 " & integer'image(to_integer(s));
    s := 0 - m; report "zero minus most negative " & integer'image(to_integer(s));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity order is end;
architecture t of order is begin
  process
    variable a : signed(7 downto 0) := to_signed(100, 8); variable c : signed(7 downto 0) := to_signed(-100, 8);
    variable m : signed(7 downto 0) := to_signed(-128, 8); variable n : signed(3 downto 0) := to_signed(-1, 4);
    variable o : signed(7 downto 0) := to_signed(-1, 8);
  begin
    report "negative below positive " & boolean'image(c < a) & " " & boolean'image(a < c);
    report "against literals " & boolean'image(c < 0) & " " & boolean'image(a > -1) & " " & boolean'image(c = -100);
    report "two negatives " & boolean'image(m < c) & " " & boolean'image(c <= m) & " " & boolean'image(m /= c);
    report "two widths " & boolean'image(n > c) & " " & boolean'image(n < a) & " " & boolean'image(n = c);
    report "same number, two widths " & boolean'image(n = o) & " " & boolean'image(n >= o);
    report "minimum " & integer'image(to_integer(minimum(a, c))) & " maximum " & integer'image(to_integer(maximum(a, c)));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity extend is end;
architecture t of extend is begin
  process
    variable a : signed(7 downto 0) := to_signed(-75, 8); variable p : signed(7 downto 0) := to_signed(75, 8);
    variable up : signed(11 downto 0); variable same : signed(7 downto 0);
    variable t : signed(3 downto 0) := to_signed(-3, 4); variable s : signed(8 downto 0);
  begin
    up := resize(a, 12); report "negative widened " & integer'image(to_integer(up));
    up := resize(p, 12); report "positive widened " & integer'image(to_integer(up));
    same := resize(a, 8); report "as wide " & integer'image(to_integer(same));
    up := resize(t, 12); report "from 4 bits " & integer'image(to_integer(up));
    s := resize(a, 9) + resize(a, 9); report "sum, widened first " & integer'image(to_integer(s));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity shift is end;
architecture t of shift is begin
  process
    variable a : signed(7 downto 0) := to_signed(-75, 8); variable p : signed(7 downto 0) := to_signed(75, 8);
    variable n : integer := 2; variable s : signed(7 downto 0);
  begin
    s := shift_right(a, 1); report "negative right 1 " & integer'image(to_integer(s));
    s := shift_right(a, n); report "negative right 2 " & integer'image(to_integer(s));
    s := shift_left(a, n); report "negative left 2 " & integer'image(to_integer(s));
    n := 7; s := shift_right(a, n); report "negative right 7 " & integer'image(to_integer(s));
    s := shift_right(p, n); report "positive right 7 " & integer'image(to_integer(s));
    n := 8; s := shift_right(a, n); report "negative right 8 " & integer'image(to_integer(s));
    n := 20; s := shift_right(a, n); report "negative right 20 " & integer'image(to_integer(s));
    s := shift_right(p, n); report "positive right 20 " & integer'image(to_integer(s));
    s := shift_left(a, n); report "left 20 " & integer'image(to_integer(s));
    s := shift_left(p, 1); report "positive left 1 " & integer'image(to_integer(s));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity divide is end;
architecture t of divide is begin
  process
    variable a : signed(7 downto 0) := to_signed(7, 8); variable b : signed(7 downto 0) := to_signed(-2, 8);
    variable c : signed(7 downto 0) := to_signed(-7, 8); variable d : signed(7 downto 0) := to_signed(2, 8);
    variable m : signed(7 downto 0) := to_signed(-128, 8); variable o : signed(7 downto 0) := to_signed(-1, 8);
  begin
    report "div " & integer'image(to_integer(a / b)) & " " & integer'image(to_integer(c / d)) & " " & integer'image(to_integer(c / b)) & " " & integer'image(to_integer(a / d));
    report "rem " & integer'image(to_integer(a rem b)) & " " & integer'image(to_integer(c rem d)) & " " & integer'image(to_integer(c rem b)) & " " & integer'image(to_integer(a rem d));
    report "mod " & integer'image(to_integer(a mod b)) & " " & integer'image(to_integer(c mod d)) & " " & integer'image(to_integer(c mod b)) & " " & integer'image(to_integer(a mod d));
    report "most negative by -1 " & integer'image(to_integer(m / o));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity convert is end;
architecture t of convert is begin
  process
    variable u : unsigned(7 downto 0) := to_unsigned(200, 8); variable s : signed(7 downto 0) := to_signed(-56, 8);
    variable a : signed(7 downto 0); variable b : unsigned(7 downto 0);
    variable n : integer := -56; variable t : signed(7 downto 0);
  begin
    a := signed(u); report "unsigned 200 as signed " & integer'image(to_integer(a));
    b := unsigned(s); report "signed -56 as unsigned " & integer'image(to_integer(b));
    t := to_signed(n, 8); report "integer to signed " & integer'image(to_integer(t));
    n := 200; t := to_signed(n, 8); report "too large " & integer'image(to_integer(t));
    n := -200; t := to_signed(n, 8); report "too negative " & integer'image(to_integer(t));
    n := 127; t := to_signed(n, 8); report "largest " & integer'image(to_integer(t));
    n := -128; t := to_signed(n, 8); report "least " & integer'image(to_integer(t));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity crosswidth is end;
architecture t of crosswidth is begin
  process
    variable u : unsigned(7 downto 0) := to_unsigned(200, 8); variable s : signed(7 downto 0) := to_signed(-56, 8);
    variable w : signed(8 downto 0); variable v : signed(15 downto 0);
    variable x : unsigned(11 downto 0); variable y : signed(11 downto 0);
  begin
    w := signed(resize(u, 9)); report "unsigned 200 as signed of 9 bits " & integer'image(to_integer(w));
    v := signed(resize(u, 16)); report "as signed of 16 bits " & integer'image(to_integer(v));
    x := resize(unsigned(s), 12); report "signed -56 as unsigned of 12 bits " & integer'image(to_integer(x));
    y := resize(s, 12); report "signed -56 as signed of 12 bits " & integer'image(to_integer(y));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity withint is end;
architecture t of withint is begin
  process
    variable a : signed(7 downto 0) := to_signed(100, 8); variable n : integer := -101;
    variable s : signed(7 downto 0);
  begin
    report "plus a literal " & integer'image(to_integer(a + 28));
    s := a + n; report "plus a negative integer " & integer'image(to_integer(s));
    s := n + a; report "a negative integer plus " & integer'image(to_integer(s));
    s := a - n; report "minus a negative integer " & integer'image(to_integer(s));
    n := -100;
    report "compare with an integer " & boolean'image(a = n) & " " & boolean'image(a > n) & " " & boolean'image(a < n);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity rollover is end;
architecture t of rollover is
  signal c : signed(2 downto 0) := to_signed(-3, 3);
  signal seen : signed(2 downto 0) := to_signed(0, 3);
begin
  process begin wait for 1 ns; seen <= c; wait; end process;
  process begin
    for i in 0 to 2 loop
      c <= c - 1; report "written " & integer'image(to_integer(c));
      wait for 0 fs; report "a delta later " & integer'image(to_integer(c));
    end loop;
    wait for 1 ns; report "the other process saw " & integer'image(to_integer(seen));
    wait;
  end process;
end;

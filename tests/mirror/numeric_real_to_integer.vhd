-- The conversion of a real to an integer gives the nearest integer, a half
-- away from zero (the standard leaves the half open; NVC and GHDL's compiled
-- back ends go away from zero): in a process, in a constant, as `natural`,
-- on the way into a vector, and where a real scales a time.

entity rounded is end;
architecture t of rounded is begin
  process
    variable a : real := 1.5; variable b : real := 2.5; variable c : real := -1.5;
    variable d : real := 2.4; variable e : real := 2.6; variable f : real := -2.6;
  begin
    report "1.5 " & integer'image(integer(a)) & " 2.5 " & integer'image(integer(b)) & " -1.5 " & integer'image(integer(c));
    report "2.4 " & integer'image(integer(d)) & " 2.6 " & integer'image(integer(e)) & " -2.6 " & integer'image(integer(f));
    wait;
  end process;
end;

entity halves is end;
architecture t of halves is begin
  process
    variable a : real := 0.5; variable b : real := -0.5; variable c : real := 0.4;
    variable d : real := -0.4; variable e : real := 3.5; variable f : real := -3.5;
    variable h : real := 8388609.0; variable i : real := -7.0;
  begin
    report "0.5 " & integer'image(integer(a)) & " -0.5 " & integer'image(integer(b)) & " 0.4 " & integer'image(integer(c)) & " -0.4 " & integer'image(integer(d)) & " 3.5 " & integer'image(integer(e)) & " -3.5 " & integer'image(integer(f));
    report "large " & integer'image(integer(h)) & " whole " & integer'image(integer(i));
    wait;
  end process;
end;

entity constants is end;
architecture t of constants is
  constant half_up : integer := integer(2.5);
  constant half_down : integer := integer(-2.5);
  constant below : integer := integer(2.4999);
begin
  process
    variable n : integer;
  begin
    report "constants " & integer'image(half_up) & " " & integer'image(half_down) & " " & integer'image(below);
    report "literals " & integer'image(integer(0.5)) & " " & integer'image(integer(-0.5)) & " " & integer'image(integer(7.5)) & " " & integer'image(integer(1.0e3 + 0.5));
    n := integer(2.5) + integer(3.5);
    report "sum " & integer'image(n);
    wait;
  end process;
end;

entity naturals is end;
architecture t of naturals is begin
  process
    variable a : real := 2.5; variable b : real := 0.4; variable c : real := -0.4; variable d : real := 0.5;
  begin
    report "2.5 " & integer'image(natural(a)) & " 0.4 " & integer'image(natural(b)) & " -0.4 " & integer'image(natural(c)) & " 0.5 " & integer'image(natural(d));
    wait;
  end process;
end;

entity naturalbelow is end;
architecture t of naturalbelow is begin
  process
    variable a : real := -0.5;
    variable n : natural;
  begin
    report "before";
    n := natural(a);
    report "after " & integer'image(n);
    wait;
  end process;
end;

library ieee; use ieee.numeric_std.all;
entity vectors is end;
architecture t of vectors is
  constant byte : unsigned(7 downto 0) := to_unsigned(integer(100.75), 8);
begin
  process
    variable r : real := 100.75; variable s : real := -3.5; variable t : real := 2.5;
    variable u : unsigned(7 downto 0);
    variable v : signed(7 downto 0);
    variable w : unsigned(3 downto 0);
  begin
    u := to_unsigned(integer(r), 8);
    v := to_signed(integer(s), 8);
    w := to_unsigned(integer(t), 4);
    report "100.75 " & integer'image(to_integer(u)) & " -3.5 " & integer'image(to_integer(v)) & " 2.5 " & integer'image(to_integer(w));
    report "constant " & integer'image(to_integer(byte)) & " literal " & integer'image(to_integer(to_unsigned(integer(7.5), 8)));
    wait;
  end process;
end;

entity timescaled is end;
architecture t of timescaled is begin
  process
    variable t : time := 3 fs; variable r : real := 0.5; variable u : time := 5 fs; variable d : real := 2.0;
    variable n : time := 10 ns; variable k : real := 0.37;
  begin
    report "3 * 0.5 " & integer'image((t * r) / 1 fs) & " 0.5 * 5 " & integer'image((r * u) / 1 fs) & " 3 / 2.0 " & integer'image((t / d) / 1 fs) & " 5 / 2.0 " & integer'image((u / d) / 1 fs);
    report "10 ns * 0.37 " & integer'image((n * k) / 1 fs);
    wait;
  end process;
end;

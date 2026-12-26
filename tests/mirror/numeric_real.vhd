-- numeric: the twin of numeric_real.siox.
entity arithmetic is end;
architecture t of arithmetic is begin
  process
    variable a : real := 1.5; variable b : real := 0.25; variable c : real := -2.5; variable two : real := 2.0;
  begin
    report "values " & real'image(a) & " " & real'image(b) & " " & real'image(c) & " " & real'image(two);
    report "sum " & real'image(a + b) & " difference " & real'image(a - b);
    report "product " & real'image(a * b) & " quotient " & real'image(a / b);
    report "negative " & real'image(a + c) & " " & real'image(c * c) & " " & real'image(c / two);
    report "minus " & real'image(-a) & " abs " & real'image(abs(c)) & " " & real'image(abs(a));
    report "grouping " & real'image(a + b * two) & " " & real'image((a + b) * two);
    report "large " & real'image(10000000000.0 * two) & " small " & real'image(0.0015 + 0.0);
    wait;
  end process;
end;

entity order is end;
architecture t of order is begin
  process
    variable a : real := 1.5; variable b : real := 0.25; variable c : real := -2.5;
  begin
    report "less " & boolean'image(a < b) & " " & boolean'image(b < a) & " " & boolean'image(c < b);
    report "equal " & boolean'image(a = 1.5) & " " & boolean'image(a = b) & " unequal " & boolean'image(a /= b);
    report "at the ends " & boolean'image(a <= 1.5) & " " & boolean'image(a >= 1.5);
    report "sign " & boolean'image(c < 0.0) & " " & boolean'image(-c > a);
    report "a tenth three times is not three tenths: " & boolean'image(0.1 + 0.1 + 0.1 = 0.3);
    wait;
  end process;
end;

library ieee; use ieee.math_real.all;
entity rounding is end;
architecture t of rounding is begin
  process
    variable a : real := 1.5; variable b : real := 2.5; variable c : real := -1.5; variable d : real := 2.4; variable e : real := -2.6;
  begin
    report "floor " & real'image(floor(a)) & " " & real'image(floor(b)) & " " & real'image(floor(c)) & " " & real'image(floor(d)) & " " & real'image(floor(e));
    report "ceil " & real'image(ceil(a)) & " " & real'image(ceil(b)) & " " & real'image(ceil(c)) & " " & real'image(ceil(d)) & " " & real'image(ceil(e));
    report "round " & real'image(round(a)) & " " & real'image(round(b)) & " " & real'image(round(c)) & " " & real'image(round(d)) & " " & real'image(round(e));
    report "trunc " & real'image(trunc(a)) & " " & real'image(trunc(b)) & " " & real'image(trunc(c)) & " " & real'image(trunc(d)) & " " & real'image(trunc(e));
    report "as integers " & integer'image(integer(floor(c))) & " " & integer'image(integer(ceil(c))) & " " & integer'image(integer(round(c))) & " " & integer'image(integer(trunc(e)));
    wait;
  end process;
end;

entity whole is end;
architecture t of whole is begin
  process
    variable n : integer := 7; variable r : real := real(n); variable k : integer;
  begin
    report "as real " & real'image(r) & " halved " & real'image(r / 2.0);
    report "integer division " & integer'image(n / 2) & " real division " & real'image(real(n) / 2.0);
    k := integer(r * 2.0); report "back " & integer'image(k);
    k := integer(-3.0); report "negative " & integer'image(k);
    r := real(-n); report "negative as real " & real'image(r);
    report "mixed " & real'image(1.5 + real(n));
    wait;
  end process;
end;

library ieee; use ieee.math_real.all;
entity digits is end;
architecture t of digits is begin
  process
    variable third : real := 1.0 / 3.0; variable c : real := -2.5;
  begin
    report "third " & to_string(third, 3) & " " & to_string(third, 6);
    report "two thirds " & to_string(2.0 * third, 3);
    report "root of two " & to_string(sqrt(2.0), 6);
    report "exact " & to_string(c, 1) & " " & to_string(c, 2);
    report "whole " & to_string(2.0, 2);
    wait;
  end process;
end;

entity toolarge is end;
architecture t of toolarge is begin
  process
    variable r : real := 1000000.0; variable n : integer := 0;
  begin
    n := integer(r); report "a million " & integer'image(n);
    r := r * r * r * r * r;
    report "before";
    n := integer(r);
    report "after " & integer'image(n);
    wait;
  end process;
end;

entity summing is end;
architecture t of summing is
  signal acc : real := 0.0;
  signal seen : real := 0.0;
begin
  process begin wait for 1 ns; seen <= acc; wait; end process;
  process begin
    for i in 1 to 3 loop acc <= acc + 0.5; report "written " & real'image(acc); end loop;
    wait for 0 fs; report "a delta later " & real'image(acc);
    for i in 1 to 3 loop acc <= acc + 0.5; wait for 0 fs; report "i " & integer'image(i) & " acc " & real'image(acc); end loop;
    wait for 1 ns; report "the other process saw " & real'image(seen);
    wait;
  end process;
end;

entity exponent is end;
architecture t of exponent is begin
  process
    variable a : real := 1.5e3; variable b : real := 2.5e-1; variable c : real := 4.0E+2; variable d : real := 1.0e0;
  begin
    report "values " & real'image(a) & " " & real'image(b) & " " & real'image(c) & " " & real'image(d);
    wait for 1.5e3 ns; report "at " & integer'image(now / 1 fs);
    wait for 2.5e-1 ns; report "at " & integer'image(now / 1 fs);
    wait;
  end process;
end;

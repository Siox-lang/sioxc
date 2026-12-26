-- numeric: the twin of numeric_integer.siox.
entity quotient is end;
architecture t of quotient is begin
  process
    variable a : integer := 7; variable b : integer := -2; variable c : integer := -7; variable d : integer := 2;
  begin
    report "7 / -2 = " & integer'image(a / b);
    report "-7 / 2 = " & integer'image(c / d);
    report "-7 / -2 = " & integer'image(c / b);
    report "7 / 2 = " & integer'image(a / d);
    report "1 / 2 = " & integer'image(1 / d) & " -1 / 2 = " & integer'image((-1) / d);
    report "back again " & integer'image((a / b) * b + a rem b) & " " & integer'image((c / d) * d + c rem d);
    wait;
  end process;
end;

entity remainder is end;
architecture t of remainder is begin
  process
    variable a : integer := 7; variable b : integer := -2; variable c : integer := -7; variable d : integer := 2;
    variable e : integer := 6; variable f : integer := -3;
  begin
    report "rem " & integer'image(a rem b) & " " & integer'image(c rem d) & " " & integer'image(c rem b) & " " & integer'image(a rem d);
    report "rem as a function " & integer'image(a rem b) & " " & integer'image(c rem d) & " " & integer'image(c rem b) & " " & integer'image(a rem d);
    report "mod " & integer'image(a mod b) & " " & integer'image(c mod d) & " " & integer'image(c mod b) & " " & integer'image(a mod d);
    report "exact " & integer'image(e rem f) & " " & integer'image(e mod f) & " " & integer'image(f mod e);
    report "smaller left " & integer'image(d rem a) & " " & integer'image(b mod a) & " " & integer'image(d mod c);
    wait;
  end process;
end;

entity grouping is end;
architecture t of grouping is begin
  process
    variable a : integer := 7; variable b : integer := 3; variable c : integer := 2;
  begin
    report "minus " & integer'image(-a) & " abs " & integer'image(abs(-a)) & " " & integer'image(abs(a));
    report "a - b - c = " & integer'image(a - b - c);
    report "a - (b - c) = " & integer'image(a - (b - c));
    report "a + b * c = " & integer'image(a + b * c);
    report "a * b + c = " & integer'image(a * b + c);
    report "a / b * c = " & integer'image(a / b * c);
    report "a * c / b = " & integer'image(a * c / b);
    report "a - b * c + c = " & integer'image(a - b * c + c);
    report "(-a) / c = " & integer'image((-a) / c) & " -(a / c) = " & integer'image(-(a / c));
    wait;
  end process;
end;

entity compare is end;
architecture t of compare is begin
  process
    variable a : integer := 7; variable b : integer := -2; variable c : integer := 7;
  begin
    report "less " & boolean'image(a < b) & " " & boolean'image(b < a) & " " & boolean'image(a < c);
    report "less or equal " & boolean'image(a <= b) & " " & boolean'image(b <= a) & " " & boolean'image(a <= c);
    report "greater " & boolean'image(a > b) & " " & boolean'image(b > a) & " " & boolean'image(a > c);
    report "greater or equal " & boolean'image(a >= b) & " " & boolean'image(b >= a) & " " & boolean'image(a >= c);
    report "equal " & boolean'image(a = c) & " " & boolean'image(a = b) & " unequal " & boolean'image(a /= c) & " " & boolean'image(a /= b);
    report "minimum " & integer'image(minimum(a, b)) & " maximum " & integer'image(maximum(a, b));
    report "the ends of 32 bits " & boolean'image(2147483647 > -2147483647) & " " & boolean'image(-2147483647 - 1 < 0);
    wait;
  end process;
end;

entity divbyzero is end;
architecture t of divbyzero is begin
  process
    variable a : integer := 7; variable z : integer := 0;
  begin
    report "before";
    report "quotient " & integer'image(a / z);
    report "after";
    wait;
  end process;
end;

entity rembyzero is end;
architecture t of rembyzero is begin
  process
    variable a : integer := 7; variable z : integer := 0;
  begin
    report "before";
    a := a rem z;
    report "after " & integer'image(a);
    wait;
  end process;
end;

entity modbyzero is end;
architecture t of modbyzero is begin
  process
    variable a : integer := 7; variable z : integer := 0;
  begin
    report "before";
    a := a mod z;
    report "after " & integer'image(a);
    wait;
  end process;
end;

entity untaken is end;
architecture t of untaken is begin
  process
    variable a : integer := 7; variable z : integer := 0; variable q : integer := -1;
  begin
    if z /= 0 then q := a / z; else q := 0; end if;
    report "guarded " & integer'image(q);
    report "zero divided " & integer'image(z / a) & " " & integer'image(z rem a);
    z := 1;
    if z /= 0 then q := a / z; else q := 0; end if;
    report "taken " & integer'image(q);
    wait;
  end process;
end;

entity ratio is port (a : in integer; b : in integer; q : out integer := 0); end;
architecture a of ratio is begin q <= a / b; end;

entity concurrent is end;
architecture t of concurrent is
  signal a : integer := 7; signal b : integer := 2; signal q : integer := 0;
begin
  u : entity work.ratio port map (a => a, b => b, q => q);
  process begin
    wait for 1 ns; report "q " & integer'image(q);
    b <= -2;
    wait for 1 ns; report "q " & integer'image(q);
    b <= 0; report "written b " & integer'image(b) & " q " & integer'image(q);
    wait for 1 ns; report "q " & integer'image(q);
    wait;
  end process;
end;

entity summing is end;
architecture t of summing is
  signal acc : integer := 0;
  signal seen : integer := 0;
begin
  process begin wait for 1 ns; seen <= acc; wait; end process;
  process begin
    for i in 1 to 3 loop acc <= acc + i; report "i " & integer'image(i) & " acc " & integer'image(acc); end loop;
    wait for 0 fs; report "a delta later " & integer'image(acc);
    for i in 1 to 3 loop acc <= acc + i; wait for 0 fs; report "i " & integer'image(i) & " acc " & integer'image(acc); end loop;
    wait for 1 ns; report "the other process saw " & integer'image(seen);
    wait;
  end process;
end;

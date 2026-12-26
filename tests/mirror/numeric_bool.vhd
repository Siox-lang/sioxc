-- numeric: the twin of numeric_bool.siox.
entity skipsright is end;
architecture t of skipsright is begin
  process
    variable z : integer := 0; variable a : integer := 7;
  begin
    report "and guards " & boolean'image(z /= 0 and a / z > 1);
    report "or guards " & boolean'image(z = 0 or a / z > 1);
    z := 2;
    report "and evaluates " & boolean'image(z /= 0 and a / z > 1);
    report "or evaluates " & boolean'image(z = 0 or a / z > 4);
    wait;
  end process;
end;

entity unguarded is end;
architecture t of unguarded is begin
  process
    variable z : integer := 0; variable a : integer := 7;
  begin
    report "before";
    report "unguarded " & boolean'image(a / z > 1 and z /= 0);
    report "after";
    wait;
  end process;
end;

entity calls is end;
architecture t of calls is
  impure function noisy (tag : integer; v : boolean) return boolean is
  begin report "evaluated " & integer'image(tag); return v; end;
begin
  process
    variable r : boolean;
  begin
    r := noisy(1, false) and noisy(2, true); report "and " & boolean'image(r);
    r := noisy(3, true) or noisy(4, false); report "or " & boolean'image(r);
    r := noisy(5, false) nand noisy(6, true); report "nand " & boolean'image(r);
    r := noisy(7, true) nor noisy(8, true); report "nor " & boolean'image(r);
    r := noisy(9, true) xor noisy(10, true); report "xor " & boolean'image(r);
    wait;
  end process;
end;

entity bothsides is end;
architecture t of bothsides is
  impure function noisy (tag : integer; v : boolean) return boolean is
  begin report "evaluated " & integer'image(tag); return v; end;
begin
  process
    variable r : boolean;
  begin
    r := noisy(1, true) and noisy(2, false); report "and " & boolean'image(r);
    r := noisy(3, false) or noisy(4, false); report "or " & boolean'image(r);
    r := noisy(5, true) nand noisy(6, true); report "nand " & boolean'image(r);
    r := noisy(7, false) nor noisy(8, true); report "nor " & boolean'image(r);
    wait;
  end process;
end;

entity bitguard is end;
architecture t of bitguard is
  type bits is array (0 to 3) of bit;
begin
  process
    variable xs : bits := ('1', '0', '1', '1'); variable i : integer := 4; variable ok : bit := '0';
    variable y : bit;
  begin
    y := ok and xs(i); report "guarded " & bit'image(y);
    i := 3; ok := '1';
    y := ok and xs(i); report "in range " & bit'image(y);
    i := 4;
    report "before";
    y := ok and xs(i); report "unguarded " & bit'image(y);
    wait;
  end process;
end;

entity values is end;
architecture t of values is begin
  process
    variable a : integer := 1; variable b : integer := 2; variable c : integer := 3;
    variable t : boolean := a < b; variable f : boolean := not t;
  begin
    report "stored " & boolean'image(t) & " " & boolean'image(f);
    report "equal " & boolean'image(t = f) & " unequal " & boolean'image(t /= f);
    report "in order " & boolean'image(a < b and b < c);
    report "out of order " & boolean'image(a < b and c < b);
    report "two comparisons agree " & boolean'image((a < b) = (b < c)) & " " & boolean'image((a < b) /= (c < b));
    report "against a literal " & boolean'image((a = 1) = true) & " " & boolean'image((a = 2) = false);
    t := t and (c > b) and (a + b = c); report "combined " & boolean'image(t);
    wait;
  end process;
end;

entity condition is end;
architecture t of condition is begin
  process
    variable t : boolean := true; variable f : boolean := false; variable ready : bit := '1'; variable n : integer := 3;
  begin
    if t then report "t taken"; else report "t not taken"; end if;
    if f then report "f taken"; else report "f not taken"; end if;
    if not f and t then report "both"; else report "not both"; end if;
    if ready then report "bit taken"; else report "bit not taken"; end if;
    ready := '0';
    if ready then report "bit taken"; else report "bit not taken"; end if;
    if n = 3 then report "three"; elsif n = 4 then report "four"; else report "other"; end if;
    n := 5;
    if n = 3 then report "three"; elsif n = 4 then report "four"; else report "other"; end if;
    wait;
  end process;
end;

entity flag is end;
architecture t of flag is
  signal done : boolean := false;
  signal count : integer := 0;
begin
  process begin wait until done; count <= count + 1; wait; end process;
  process begin
    done <= true; report "written " & boolean'image(done);
    wait for 0 fs; report "a delta later " & boolean'image(done) & " count " & integer'image(count);
    wait for 0 fs; report "two later count " & integer'image(count);
    done <= not done; report "written " & boolean'image(done);
    wait for 1 ns; report "after 1ns " & boolean'image(done) & " count " & integer'image(count);
    wait;
  end process;
end;

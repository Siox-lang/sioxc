-- numeric: the twin of numeric_ranged.siox.
entity ofvariable is end;
architecture t of ofvariable is begin
  process
    variable v : integer range 0 to 9 := 9; variable n : integer := 9;
  begin
    report "v " & integer'image(v);
    report "v + 1 in an expression " & integer'image(v + 1);
    n := n + 1;
    report "n " & integer'image(n);
    v := n;
    report "after " & integer'image(v);
    wait;
  end process;
end;

entity ofsignal is end;
architecture t of ofsignal is
  signal s : integer range 0 to 9 := 9;
  signal seen : integer := 0;
begin
  process begin wait for 1 ns; seen <= s; wait; end process;
  process
    variable n : integer := 10;
  begin
    report "s " & integer'image(s);
    s <= n;
    report "written " & integer'image(s);
    wait for 0 fs;
    report "a delta later " & integer'image(s);
    wait;
  end process;
end;

entity backinrange is end;
architecture t of backinrange is
  signal s : integer range 0 to 9 := 9;
  signal seen : integer := 0;
begin
  process begin wait for 1 ns; seen <= s; wait; end process;
  process
    variable n : integer := 10;
  begin
    report "s " & integer'image(s);
    s <= n;
    s <= 3;
    report "written twice " & integer'image(s);
    wait for 0 fs;
    report "a delta later " & integer'image(s);
    wait;
  end process;
end;

entity counter is end;
architecture t of counter is begin
  process
    variable c : integer range 0 to 3 := 0;
  begin
    for i in 0 to 5 loop
      report "c " & integer'image(c);
      c := c + 1;
    end loop;
    report "done";
    wait;
  end process;
end;

entity ticking is end;
architecture t of ticking is
  signal c : integer range 0 to 3 := 1;
  signal seen : integer := 0;
begin
  process begin wait for 1 ns; seen <= c; wait; end process;
  process begin
    for i in 0 to 5 loop
      c <= c + 1; report "written " & integer'image(c);
      wait for 0 fs; report "a delta later " & integer'image(c);
    end loop;
    report "done";
    wait;
  end process;
end;

entity nonegative is end;
architecture t of nonegative is begin
  process
    variable n : natural := 2;
  begin
    report "n " & integer'image(n);
    n := n - 1; report "n " & integer'image(n);
    n := n - 1; report "n " & integer'image(n);
    n := n - 1; report "n " & integer'image(n);
    wait;
  end process;
end;

entity positives is end;
architecture t of positives is begin
  process
    variable p : positive := 2; variable d : integer := 1;
  begin
    report "p " & integer'image(p);
    p := p - d; report "p " & integer'image(p);
    p := p - d; report "p " & integer'image(p);
    wait;
  end process;
end;

entity bothends is end;
architecture t of bothends is begin
  process
    variable v : integer range -4 to 3 := -4; variable d : integer := 7;
  begin
    report "v " & integer'image(v);
    v := v + d; report "v " & integer'image(v);
    v := v - d; report "v " & integer'image(v);
    v := v - 1; report "v " & integer'image(v);
    wait;
  end process;
end;

entity argument is end;
architecture t of argument is
  subtype digit_t is integer range 0 to 9;
  function digit (x : digit_t) return integer is begin return x * 2; end;
begin
  process
    variable n : integer := 9;
  begin
    report "digit " & integer'image(digit(n));
    n := 10;
    report "before";
    report "digit " & integer'image(digit(n));
    report "after";
    wait;
  end process;
end;

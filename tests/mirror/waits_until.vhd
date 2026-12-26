-- `wait until` without a timeout: a condition that holds already, one that
-- holds for one delta cycle only, conditions over two signals, over a signal
-- and a variable, through a function, over a field and an element.

entity holdsalready is end;
architecture t of holdsalready is
  signal m : integer := 5;
begin
  waiter : process begin
    wait until m = 5; report "woken at " & integer'image(now / 1 fs) & " m " & integer'image(m);
    wait until m = 5; report "woken again at " & integer'image(now / 1 fs) & " m " & integer'image(m);
    wait;
  end process;
  writer : process begin wait for 3 ns; m <= 6; wait for 1 ns; m <= 5; wait for 2 ns; m <= 4; wait for 2 ns; m <= 5; wait; end process;
end;

entity onedeltatrue is end;
architecture t of onedeltatrue is
  signal x : integer := 0;
begin
  writer : process begin wait for 2 ns; x <= 1; wait for 0 fs; x <= 0; wait; end process;
  waiter : process begin
    wait until x = 1; report "woken at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait for 0 fs; report "a delta later x " & integer'image(x);
    wait until x = 0 for 3 ns; report "no event on x until " & integer'image(now / 1 fs);
    wait;
  end process;
end;

entity nopulse is end;
architecture t of nopulse is
  signal x : integer := 0;
begin
  writer : process begin wait for 2 ns; x <= 1; x <= 0; wait for 2 ns; x <= 2; wait; end process;
  waiter : process begin
    wait until x = 1 for 3 ns; report "waiter at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait until x = 2; report "waiter at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait;
  end process;
end;

entity twosignals is end;
architecture t of twosignals is
  signal a : integer := 0; signal b : integer := 0;
begin
  writer : process begin wait for 1 ns; a <= 1; wait for 1 ns; b <= 1; wait for 1 ns; a <= 0; wait for 1 ns; b <= 2; wait for 1 ns; a <= 2; wait; end process;
  waiter : process begin
    wait until a = 1 and b = 1; report "both at " & integer'image(now / 1 fs) & " a " & integer'image(a) & " b " & integer'image(b);
    wait until a = b; report "equal at " & integer'image(now / 1 fs) & " a " & integer'image(a) & " b " & integer'image(b);
    wait until a = 0 or b = 0 for 4 ns; report "neither is 0 at " & integer'image(now / 1 fs) & " a " & integer'image(a) & " b " & integer'image(b);
    wait;
  end process;
end;

entity stilltrue is end;
architecture t of stilltrue is
  signal a : integer := 4; signal b : integer := 6;
begin
  writer : process begin wait for 1 ns; a <= 5; wait for 1 ns; a <= 6; b <= 4; wait; end process;
  waiter : process begin wait until a + b = 10; report "sum at " & integer'image(now / 1 fs) & " a " & integer'image(a) & " b " & integer'image(b); wait; end process;
end;

entity samevalue is end;
architecture t of samevalue is
  signal x : integer := 5; signal y : integer := 0;
begin
  writer : process begin wait for 1 ns; x <= 5; wait for 1 ns; y <= 1; wait for 1 ns; x <= 5; wait for 1 ns; x <= 6; wait for 1 ns; x <= 5; wait; end process;
  waiter : process begin wait until x = 5 or y = 7; report "woken at " & integer'image(now / 1 fs) & " x " & integer'image(x); wait; end process;
end;

entity signalandvariable is end;
architecture t of signalandvariable is
  signal x : integer := 0;
begin
  writer : process begin for i in 0 to 5 loop wait for 1 ns; x <= x + 1; end loop; wait; end process;
  waiter : process
    variable want : integer := 2;
  begin
    wait until x = want; report "first at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    want := want * 2;
    wait until x = want; report "second at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait;
  end process;
end;

entity attimezero is end;
architecture t of attimezero is
  signal x : integer := 0; signal go : boolean := false;
begin
  writer : process begin x <= 2; go <= true; wait; end process;
  waiter : process begin wait until x = 2; report "x at " & integer'image(now / 1 fs) & " is " & integer'image(x); wait; end process;
  flag : process
    variable t : integer := 0;
  begin wait until go; t := now / 1 fs; wait for 1 ns; report "go was seen at " & integer'image(t); wait; end process;
end;

entity throughcall is end;
architecture t of throughcall is
  function twice (v : integer) return integer is begin return v * 2; end;
  signal x : integer := 0;
begin
  writer : process begin for i in 0 to 3 loop wait for 1 ns; x <= x + 1; end loop; wait; end process;
  waiter : process begin
    wait until twice(x) = 4; report "at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait until twice(x) > 4 for 5 ns; report "at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait;
  end process;
end;

entity fieldandelement is end;
architecture t of fieldandelement is
  type pair is record a : integer; b : boolean; end record;
  type ints is array (0 to 2) of integer;
  signal p : pair := (a => 0, b => false); signal xs : ints := (0, 0, 0);
begin
  writer : process begin wait for 1 ns; p.a <= 5; xs(0) <= 5; wait for 1 ns; p.b <= true; wait for 1 ns; xs(1) <= 5; wait for 1 ns; p.a <= 6; xs(2) <= 5; wait; end process;
  onfield : process begin
    wait until p.b; report "field b at " & integer'image(now / 1 fs) & " a " & integer'image(p.a);
    wait until p.a = 6; report "field a at " & integer'image(now / 1 fs) & " a " & integer'image(p.a);
    wait;
  end process;
  onelement : process
    variable t : integer := 0; variable seen : integer := 0;
  begin
    wait until xs(1) = 5; t := now / 1 fs; seen := xs(0) + xs(1) + xs(2);
    wait for 500 ps; report "element 1 at " & integer'image(t) & " sum then " & integer'image(seen);
    wait;
  end process;
end;

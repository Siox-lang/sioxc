-- Delayed writes (`after`): when the value is taken and when it shows, a
-- delay of no time, a later write that replaces or keeps a pending one
-- (inertial delay), a concurrent delayed assignment that swallows a short
-- pulse.

entity delayedwrite is end;
architecture t of delayedwrite is
  signal x : integer := 0;
begin
  writer : process begin x <= 5 after 3 ns; wait for 1 ns; report "writer at " & integer'image(now / 1 fs) & " reads " & integer'image(x); wait; end process;
  reader : process begin
    wait for 2999999 fs; report "at " & integer'image(now / 1 fs) & " x " & integer'image(x) & " event " & boolean'image(x'event);
    wait for 1 fs; report "at " & integer'image(now / 1 fs) & " x " & integer'image(x) & " event " & boolean'image(x'event);
    wait for 0 fs; report "a delta later x " & integer'image(x) & " event " & boolean'image(x'event);
    wait;
  end process;
end;

entity valuewhenwritten is end;
architecture t of valuewhenwritten is
  signal x : integer := 0; signal s : integer := 1;
begin
  writer : process
    variable v : integer := 1; variable d : time := 1 ns;
  begin
    x <= v + s after d * 2; v := 10; s <= 20; d := 5 ns;
    wait for 1 ns; v := 100; s <= 200;
    wait;
  end process;
  reader : process begin wait on x; report "at " & integer'image(now / 1 fs) & " x " & integer'image(x) & " s " & integer'image(s); wait; end process;
end;

entity nodelay is end;
architecture t of nodelay is
  signal x : integer := 0; signal y : integer := 0;
begin
  writer : process begin wait for 1 ns; x <= 1 after 0 fs; y <= 1; wait; end process;
  reader : process begin
    wait for 1 ns; report "at " & integer'image(now / 1 fs) & " x " & integer'image(x) & " y " & integer'image(y);
    wait for 0 fs; report "a delta later x " & integer'image(x) & " y " & integer'image(y);
    wait;
  end process;
end;

entity laterreplaces is end;
architecture t of laterreplaces is
  signal x : integer := 0;
begin
  writer : process begin x <= 1 after 2 ns; wait for 1 ns; x <= 2 after 2 ns; wait; end process;
  reader : process begin
    for i in 0 to 2 loop wait on x for 4 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " x " & integer'image(x); end loop;
    wait;
  end process;
end;

entity samevaluekept is end;
architecture t of samevaluekept is
  signal x : integer := 0;
begin
  writer : process begin x <= 1 after 2 ns; wait for 1 ns; x <= 1 after 2 ns; wait; end process;
  reader : process begin
    for i in 0 to 2 loop wait on x for 4 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " x " & integer'image(x); end loop;
    wait;
  end process;
end;

entity earlierdeletes is end;
architecture t of earlierdeletes is
  signal x : integer := 0;
begin
  writer : process begin x <= 1 after 5 ns; x <= 2 after 2 ns; wait; end process;
  reader : process begin
    for i in 0 to 2 loop wait on x for 4 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " x " & integer'image(x); end loop;
    wait;
  end process;
end;

entity keptrun is end;
architecture t of keptrun is
  signal x : integer := 0;
begin
  writer : process begin x <= 1 after 1 ns; x <= 2 after 2 ns; x <= 2 after 3 ns; wait; end process;
  reader : process begin
    for i in 0 to 2 loop wait on x for 4 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " x " & integer'image(x); end loop;
    wait;
  end process;
end;

entity brokenrun is end;
architecture t of brokenrun is
  signal x : integer := 0;
begin
  writer : process begin x <= 2 after 1 ns; x <= 1 after 2 ns; x <= 2 after 3 ns; wait; end process;
  reader : process begin
    for i in 0 to 2 loop wait on x for 4 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " x " & integer'image(x); end loop;
    wait;
  end process;
end;

entity shortpulse is end;
architecture t of shortpulse is
  signal x : bit := '0'; signal y : bit := '0';
begin
  y <= x after 2 ns;
  writer : process begin wait for 1 ns; x <= '1'; wait for 1 ns; x <= '0'; wait for 3 ns; x <= '1'; wait for 3 ns; x <= '0'; wait; end process;
  reader : process begin
    for i in 0 to 2 loop wait on y for 20 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " y " & bit'image(y); end loop;
    wait;
  end process;
end;

entity exactpulse is end;
architecture t of exactpulse is
  signal x : bit := '0'; signal y : bit := '0';
begin
  y <= x after 2 ns;
  writer : process begin wait for 1 ns; x <= '1'; wait for 2 ns; x <= '0'; wait for 4 ns; x <= '1'; wait for 1999999 fs; x <= '0'; wait; end process;
  reader : process begin
    for i in 0 to 3 loop wait on y for 20 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " y " & bit'image(y); end loop;
    wait;
  end process;
end;

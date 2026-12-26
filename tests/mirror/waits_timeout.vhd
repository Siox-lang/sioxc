-- `wait until ... for`: the timeout alone, the event first, a timeout that
-- falls on the time of the event, a zero timeout, a timer that is not
-- restarted by an event that leaves the condition false, a condition over
-- variables only.

entity timesout is end;
architecture t of timesout is
  signal x : integer := 0;
begin
  writer : process begin wait for 9 ns; x <= 1; wait; end process;
  waiter : process begin
    wait for 1 ns;
    wait until x = 1 for 5 ns; report "ended at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait until x = 1 for 5 ns; report "ended at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait;
  end process;
end;

entity eventfirst is end;
architecture t of eventfirst is
  signal x : integer := 0;
begin
  writer : process begin wait for 2 ns; x <= 1; wait for 8 ns; x <= 2; wait; end process;
  waiter : process begin
    wait until x = 1 for 5 ns; report "ended at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait until x = 2; report "then at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait until x = 3 for 1 ns; report "last at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait;
  end process;
end;

entity holdsuntiltimeout is end;
architecture t of holdsuntiltimeout is
  signal n : integer := 5;
begin
  other : process begin wait for 1 ns; n <= 5; wait; end process;
  waiter : process begin wait until n = 5 for 10 ns; report "ended at " & integer'image(now / 1 fs) & " n " & integer'image(n); wait; end process;
end;

entity writeattimeout is end;
architecture t of writeattimeout is
  signal x : integer := 0;
begin
  writer : process begin wait for 5 ns; x <= 1; wait; end process;
  waiter : process begin
    wait until x = 1 for 5 ns; report "ended at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait until x = 1 for 5 ns; report "ended at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait;
  end process;
end;

entity eventattimeout is end;
architecture t of eventattimeout is
  signal x : integer := 0;
begin
  writer : process begin x <= 1 after 5 ns; wait; end process;
  waiter : process begin
    wait until x = 1 for 5 ns; report "ended at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait until x = 1 for 5 ns; report "ended at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait;
  end process;
end;

entity zerotimeout is end;
architecture t of zerotimeout is
  signal x : integer := 0;
begin
  writer : process begin wait for 1 ns; x <= 1; wait for 0 fs; wait for 0 fs; x <= 2; wait; end process;
  waiter : process begin
    wait for 1 ns;
    wait until x = 7 for 0 fs; report "ended at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait until x = 7 for 0 fs; report "ended at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait until x = 2 for 0 fs; report "ended at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait until x = 2 for 0 fs; report "ended at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait;
  end process;
end;

entity timernotrestarted is end;
architecture t of timernotrestarted is
  signal x : integer := 0;
begin
  writer : process begin wait for 3 ns; x <= 2; wait for 1 ns; x <= 3; wait; end process;
  waiter : process begin wait until x = 1 for 5 ns; report "ended at " & integer'image(now / 1 fs) & " x " & integer'image(x); wait; end process;
end;

entity timeoutvalue is end;
architecture t of timeoutvalue is
  signal x : integer := 0;
begin
  writer : process begin wait for 20 ns; x <= 1; wait; end process;
  waiter : process
    variable t : time := 1500 ps;
  begin
    wait until x = 1 for t; report "ended at " & integer'image(now / 1 fs);
    wait until x = 1 for t * 2; report "ended at " & integer'image(now / 1 fs);
    wait until x = 1 for t + 500 ps; report "ended at " & integer'image(now / 1 fs);
    t := t / 3;
    wait until x = 1 for t; report "ended at " & integer'image(now / 1 fs);
    wait;
  end process;
end;

entity edgeortimeout is end;
architecture t of edgeortimeout is
  signal clk : bit := '0';
begin
  gen : process begin wait for 2 ns; clk <= '1'; wait for 1 ns; clk <= '0'; wait for 6 ns; clk <= '1'; wait for 1 ns; clk <= '0'; wait; end process;
  waiter : process begin
    for i in 0 to 4 loop
      wait until clk'event and clk = '1' for 3 ns; report integer'image(i) & " ended at " & integer'image(now / 1 fs) & " clk " & bit'image(clk);
    end loop;
    wait;
  end process;
end;

entity variableonly is end;
architecture t of variableonly is
  signal tick : integer := 0;
begin
  stuck : process
    variable own : integer := 1;
    variable v : integer := 1;
  begin
    report "before the wait v " & integer'image(v) & " own " & integer'image(own);
    wait until v = 1 for 3 ns; report "after the first at " & integer'image(now / 1 fs) & " tick " & integer'image(tick);
    wait until own = 1 for 3 ns; report "after the second at " & integer'image(now / 1 fs) & " tick " & integer'image(tick);
    wait;
  end process;
  other : process begin wait for 2 ns; tick <= 1; wait for 2 ns; tick <= 2; wait; end process;
end;

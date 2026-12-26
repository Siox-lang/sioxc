-- `wait on`: an event on one signal and on several, an event at time zero,
-- a write of the same value, two events in one time step, `'event` as read
-- by the woken process and a delta cycle later, a wait chosen by a branch.

entity eachchange is end;
architecture t of eachchange is
  signal x : integer := 0;
begin
  writer : process begin wait for 1 ns; x <= 3; wait for 2 ns; x <= -1; wait for 3 ns; x <= 0; wait; end process;
  waiter : process begin
    for i in 0 to 2 loop wait on x; report integer'image(i) & " at " & integer'image(now / 1 fs) & " x " & integer'image(x) & " old " & integer'image(x'last_value); end loop;
    wait;
  end process;
end;

entity eventatzero is end;
architecture t of eventatzero is
  signal x : integer := 4; signal y : integer := 4;
begin
  writer : process begin x <= 5; wait for 2 ns; y <= 6; wait; end process;
  onx : process begin wait on x; report "x changed at " & integer'image(now / 1 fs) & " to " & integer'image(x); wait; end process;
  ony : process
    variable t : integer := 0;
  begin wait on y; t := now / 1 fs; wait for 1 ns; report "y changed at " & integer'image(t) & " to " & integer'image(y); wait; end process;
end;

entity samevaluenoevent is end;
architecture t of samevaluenoevent is
  signal x : integer := 2;
begin
  writer : process begin wait for 1 ns; x <= 2; wait for 1 ns; x <= 2; wait for 1 ns; x <= 3; wait for 1 ns; x <= 3; wait for 1 ns; x <= 2; wait; end process;
  waiter : process begin
    wait on x; report "first at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait on x; report "second at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait;
  end process;
end;

entity ontwo is end;
architecture t of ontwo is
  signal a : integer := 0; signal b : integer := 0;
begin
  writer : process begin wait for 1 ns; a <= 1; wait for 1 ns; b <= 1; wait for 1 ns; a <= 2; b <= 2; wait for 1 ns; a <= 3; wait; end process;
  waiter : process begin
    for i in 0 to 3 loop wait on a, b; report integer'image(i) & " at " & integer'image(now / 1 fs) & " a " & integer'image(a) & " b " & integer'image(b); end loop;
    wait;
  end process;
end;

entity twoeventsonetime is end;
architecture t of twoeventsonetime is
  signal x : bit := '0';
begin
  writer : process begin wait for 2 ns; x <= '1'; wait for 0 fs; x <= '0'; wait; end process;
  waiter : process begin
    wait on x; report "first at " & integer'image(now / 1 fs) & " x " & bit'image(x);
    wait on x; report "second at " & integer'image(now / 1 fs) & " x " & bit'image(x);
    wait for 1 ns; report "settled at " & integer'image(now / 1 fs) & " x " & bit'image(x);
    wait;
  end process;
end;

entity eventflag is end;
architecture t of eventflag is
  signal x : integer := 0;
begin
  writer : process begin wait for 2 ns; x <= 1; wait for 2 ns; x <= 2 after 1 ns; wait; end process;
  reader : process begin
    report "at start event " & boolean'image(x'event);
    wait on x; report "woken at " & integer'image(now / 1 fs) & " event " & boolean'image(x'event);
    wait for 0 fs; report "a delta later event " & boolean'image(x'event);
    wait for 2 ns; report "at " & integer'image(now / 1 fs) & " x " & integer'image(x) & " event " & boolean'image(x'event);
    wait for 1 ns; report "at " & integer'image(now / 1 fs) & " x " & integer'image(x) & " event " & boolean'image(x'event);
    wait;
  end process;
end;

entity ownevent is end;
architecture t of ownevent is
  signal x : integer := 0; signal seen : integer := 0;
begin
  me : process begin
    wait for 1 ns; x <= 8;
    wait on x; report "own event at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    x <= 8;
    wait on x for 2 ns; report "no event until " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait;
  end process;
  other : process begin wait on x; seen <= x; wait for 1 ns; report "other saw " & integer'image(seen); wait; end process;
end;

entity onwithmore is end;
architecture t of onwithmore is
  signal x : integer := 0; signal y : integer := 0;
begin
  writer : process begin wait for 1 ns; y <= 1; wait for 1 ns; x <= 1; wait for 1 ns; y <= 2; wait for 1 ns; x <= 2; wait for 4 ns; x <= 3; wait; end process;
  waiter : process begin
    wait on x until y = 2; report "x with y 2 at " & integer'image(now / 1 fs) & " x " & integer'image(x) & " y " & integer'image(y);
    wait on x for 2 ns; report "timed out at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait on x for 3 ns; report "event at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait;
  end process;
end;

entity bothedges is end;
architecture t of bothedges is
  signal clk : bit := '0';
begin
  gen : process begin for i in 0 to 4 loop wait for 3 ns; clk <= not clk; end loop; wait; end process;
  count : process
    variable edges : integer := 0;
  begin
    while edges < 5 loop wait on clk; edges := edges + 1; end loop;
    report integer'image(edges) & " edges, the last at " & integer'image(now / 1 fs) & " clk " & bit'image(clk);
    wait;
  end process;
end;

entity waitinbranch is end;
architecture t of waitinbranch is
  signal x : integer := 0;
begin
  writer : process begin wait for 2 ns; x <= 1; wait for 2500 ps; x <= 2; wait; end process;
  waiter : process begin
    for i in 0 to 4 loop
      if x = 0 then wait on x; report integer'image(i) & " event at " & integer'image(now / 1 fs) & " x " & integer'image(x);
      elsif x = 1 then wait for 1 ns; report integer'image(i) & " time at " & integer'image(now / 1 fs) & " x " & integer'image(x);
      else wait for 0 fs; report integer'image(i) & " delta at " & integer'image(now / 1 fs) & " x " & integer'image(x);
      end if;
    end loop;
    wait;
  end process;
end;

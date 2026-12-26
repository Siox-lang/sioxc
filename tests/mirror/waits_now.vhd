-- `now` and the type time: the time at the start, across delta cycles and
-- waits, the units fs ps ns us ms, sums, differences, products and ratios
-- of times, a time held in a signal, a wait for a computed time, a wait
-- for a negative time.

entity nowatpoints is end;
architecture t of nowatpoints is
begin
  process begin
    report "start " & integer'image(now / 1 fs);
    wait for 0 fs; report "a delta later " & integer'image(now / 1 fs);
    wait for 1 fs; report "after 1fs " & integer'image(now / 1 fs);
    wait for 0 fs; wait for 0 fs; report "two deltas later " & integer'image(now / 1 fs);
    wait for 999 fs; report "after 999fs more " & integer'image(now / 1 fs);
    wait for 7 ns; report "after 7ns more " & integer'image(now / 1 fs);
    wait;
  end process;
end;

entity timeunits is end;
architecture t of timeunits is
begin
  process begin
    wait for 1 fs; report "1fs: " & integer'image(now / 1 fs) & " fs";
    wait for 1 ps; report "1ps more: " & integer'image(now / 1 fs) & " fs";
    wait for 1 ns; report "1ns more: " & integer'image(now / 1 fs) & " fs";
    wait for 1 us; report "1us more: " & integer'image(now / 1 ps) & " ps";
    wait for 1 ms; report "1ms more: " & integer'image(now / 1 ns) & " ns";
    report "in us " & integer'image(now / 1 us) & " in ms " & integer'image(now / 1 ms);
    wait for 3 sec; report "3s more: " & integer'image(now / 1 us) & " us";
    wait;
  end process;
end;

entity timesums is end;
architecture t of timesums is
begin
  process
    variable a : time := 3 ns; variable b : time := 500 ps;
    variable c : time := 0 fs;
  begin
    c := a + b; report "sum " & integer'image(c / 1 fs);
    c := a - b; report "difference " & integer'image(c / 1 fs);
    c := b * 7; report "product " & integer'image(c / 1 fs);
    c := 3 * b; report "product from the left " & integer'image(c / 1 fs);
    c := a / 4; report "quotient " & integer'image(c / 1 fs);
    report "ratio " & integer'image(a / b) & " and " & integer'image(b / a);
    report "ratio truncated " & integer'image((a + b) / 1 ns);
    c := b - a; report "negative " & integer'image(c / 1 fs);
    wait;
  end process;
end;

entity timeorder is end;
architecture t of timeorder is
begin
  process
    variable a : time := 1000 ps; variable b : time := 1 ns; variable c : time := 1001 ps;
  begin
    report "equal " & boolean'image(a = b) & " less " & boolean'image(a < b) & " greater " & boolean'image(c > b);
    report "at most " & boolean'image(a <= b) & " at least " & boolean'image(b >= c) & " differ " & boolean'image(a /= c);
    wait for a;
    report "now is b " & boolean'image(now = b) & " now below c " & boolean'image(now < c);
    wait;
  end process;
end;

entity elapsed is end;
architecture t of elapsed is
  signal x : integer := 0;
begin
  writer : process begin wait for 3500 ps; x <= 1; wait; end process;
  waiter : process
    variable t0 : time := 0 fs; variable took : time := 0 fs;
  begin
    wait for 1 ns;
    t0 := now;
    wait until x = 1;
    took := now - t0;
    report "waited " & integer'image(took / 1 fs) & " fs, since the start " & integer'image(now / 1 fs) & " fs";
    wait for took * 2; report "twice as long again: " & integer'image(now / 1 fs);
    wait;
  end process;
end;

entity stampsignal is end;
architecture t of stampsignal is
  signal stamp : time := 0 fs;
begin
  marker : process begin wait for 2 ns; stamp <= now; wait for 3 ns; stamp <= now; wait; end process;
  reader : process begin
    wait for 2 ns; report "at " & integer'image(now / 1 fs) & " stamp " & integer'image(stamp / 1 fs);
    wait for 0 fs; report "a delta later stamp " & integer'image(stamp / 1 fs);
    wait on stamp; report "event at " & integer'image(now / 1 fs) & " stamp " & integer'image(stamp / 1 fs);
    wait;
  end process;
end;

entity computedwaits is end;
architecture t of computedwaits is
begin
  process
    variable step : time := 1 ns;
  begin
    for i in 0 to 3 loop
      wait for step; report "step " & integer'image(i) & " ends at " & integer'image(now / 1 fs);
      step := step * 2;
    end loop;
    wait for step - 15 ns; report "one more ns: " & integer'image(now / 1 fs);
    wait;
  end process;
end;

entity timeinfunction is end;
architecture t of timeinfunction is
  function longer (a : time; b : time) return time is begin if a < b then return b; end if; return a; end;
begin
  process begin
    wait for longer(2 ns, 1500 ps); report "the longer: " & integer'image(now / 1 fs);
    wait for longer(100 ps, 1 ns) + longer(1 fs, 0 fs); report "and on: " & integer'image(now / 1 fs);
    wait;
  end process;
end;

entity negativewait is end;
architecture t of negativewait is
begin
  process
    variable a : time := 3 ns; variable b : time := 1 ns;
  begin
    wait for 1 ns; report "before at " & integer'image(now / 1 fs);
    wait for b - a; report "this is not reached";
    wait;
  end process;
end;

entity negativetimeout is end;
architecture t of negativetimeout is
  signal x : integer := 0;
begin
  writer : process begin wait for 5 ns; x <= 1; wait; end process;
  waiter : process
    variable a : time := 3 ns; variable b : time := 1 ns;
  begin
    wait for 1 ns; report "before at " & integer'image(now / 1 fs);
    wait until x = 1 for b - a; report "this is not reached";
    wait;
  end process;
end;

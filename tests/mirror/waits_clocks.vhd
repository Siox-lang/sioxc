-- Clock generators written in the test and their readers: sampling at and
-- between the edges, edges at time zero, two clocks, a divider, a clock
-- derived a delta cycle behind another, a clock made of delayed writes.

entity sampleatandbetween is end;
architecture t of sampleatandbetween is
  signal clk : bit := '0';
begin
  gen : process begin for i in 0 to 5 loop wait for 5 ns; clk <= not clk; end loop; wait; end process;
  reader : process begin
    wait for 5 ns; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk);
    wait for 2500 ps; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk);
    wait for 2500 ps; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk);
    wait for 0 fs; report "a delta later clk " & bit'image(clk);
    wait for 4999999 fs; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk);
    wait for 1 fs; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk);
    wait for 1 fs; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk);
    wait;
  end process;
end;

entity edgetimes is end;
architecture t of edgetimes is
  signal clk : bit := '0';
begin
  gen : process begin for i in 0 to 5 loop wait for 2 ns; clk <= not clk; end loop; wait; end process;
  up : process begin for i in 0 to 2 loop wait until clk'event and clk = '1'; report "rise " & integer'image(i) & " at " & integer'image(now / 1 fs); end loop; wait; end process;
  down : process begin for i in 0 to 2 loop wait until clk'event and clk = '0'; report "fall " & integer'image(i) & " at " & integer'image(now / 1 fs); end loop; wait; end process;
end;

entity edgeatstart is end;
architecture t of edgeatstart is
  signal high : bit := '1'; signal set : bit := '0';
begin
  setter : process begin set <= '1'; wait for 3 ns; high <= '0'; wait for 3 ns; high <= '1'; wait; end process;
  onhigh : process begin wait until high'event and high = '1'; report "high rose at " & integer'image(now / 1 fs); wait; end process;
  onset : process
    variable t : integer := 0;
  begin wait until set'event and set = '1'; t := now / 1 fs; wait for 1 ns; report "set rose at " & integer'image(t); wait; end process;
end;

entity dutycycle is end;
architecture t of dutycycle is
  signal clk : bit := '0';
begin
  gen : process begin for i in 0 to 2 loop wait for 3 ns; clk <= '1'; wait for 1 ns; clk <= '0'; end loop; wait; end process;
  reader : process
    variable t0 : time := 0 fs; variable high : time := 0 fs;
  begin
    for i in 0 to 2 loop
      wait until clk'event and clk = '1'; t0 := now;
      wait until clk'event and clk = '0'; high := now - t0;
      report "pulse " & integer'image(i) & " from " & integer'image(t0 / 1 fs) & " lasts " & integer'image(high / 1 fs);
    end loop;
    wait;
  end process;
end;

entity twoclocks is end;
architecture t of twoclocks is
  signal a : bit := '0'; signal b : bit := '0';
begin
  gena : process begin for i in 0 to 3 loop wait for 2 ns; a <= not a; end loop; wait; end process;
  genb : process begin for i in 0 to 1 loop wait for 3 ns; b <= not b; end loop; wait; end process;
  reader : process begin
    for i in 0 to 4 loop wait on a, b; report integer'image(i) & " at " & integer'image(now / 1 fs) & " a " & bit'image(a) & " b " & bit'image(b); end loop;
    wait;
  end process;
end;

entity divider is end;
architecture t of divider is
  signal clk : bit := '0'; signal half : bit := '0';
begin
  gen : process begin for i in 0 to 7 loop wait for 1 ns; clk <= not clk; end loop; wait; end process;
  div : process begin for i in 0 to 3 loop wait until clk'event and clk = '1'; half <= not half; end loop; wait; end process;
  reader : process begin
    for i in 0 to 3 loop
      wait until clk'event and clk = '1'; report "edge " & integer'image(i) & " at " & integer'image(now / 1 fs) & " half " & bit'image(half);
      wait for 500 ps; report "between half " & bit'image(half);
    end loop;
    wait;
  end process;
end;

entity derivedclock is end;
architecture t of derivedclock is
  signal clk : bit := '0'; signal en : bit := '1'; signal gated : bit := '0'; signal d : integer := 0;
begin
  gated <= clk and en;
  gen : process begin for i in 0 to 3 loop wait for 5 ns; clk <= not clk; end loop; wait; end process;
  writer : process begin for i in 0 to 1 loop wait until clk'event and clk = '1'; d <= d + 1; end loop; wait; end process;
  early : process
    variable r : integer := 0;
  begin wait until clk'event and clk = '1'; r := d; wait for 1 ns; report "on clk read " & integer'image(r); wait; end process;
  late : process
    variable r : integer := 0;
  begin wait until gated'event and gated = '1'; r := d; wait for 2 ns; report "on gated read " & integer'image(r); wait; end process;
end;

entity wokentogether is end;
architecture t of wokentogether is
  signal clk : bit := '0'; signal n : integer := 0;
begin
  gen : process begin for i in 0 to 3 loop wait for 5 ns; clk <= not clk; end loop; wait; end process;
  count : process begin for i in 0 to 1 loop wait until clk'event and clk = '1'; n <= n + 1; end loop; wait; end process;
  reader : process begin
    wait until clk'event and clk = '1'; report "edge at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 0 fs; report "a delta later n " & integer'image(n);
    wait until clk = '1'; report "level at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " n " & integer'image(n);
    wait until clk = '0'; report "low at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " n " & integer'image(n);
    wait;
  end process;
end;

entity delayededges is end;
architecture t of delayededges is
  signal clk : bit := '0';
begin
  gen : process begin for i in 0 to 3 loop clk <= not clk after 5 ns; wait for 5 ns; end loop; wait; end process;
  reader : process begin
    report "at start clk " & bit'image(clk);
    wait for 5 ns; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " event " & boolean'image(clk'event);
    wait for 5 ns; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " event " & boolean'image(clk'event);
    wait for 2 ns; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " event " & boolean'image(clk'event);
    wait until clk'event and clk = '1'; report "rise at " & integer'image(now / 1 fs);
    wait until clk'event and clk = '0'; report "fall at " & integer'image(now / 1 fs);
    wait for 5 ns; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " event " & boolean'image(clk'event);
    wait;
  end process;
end;

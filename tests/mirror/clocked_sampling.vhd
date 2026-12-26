-- A clock made in the test, and what the test reads when it samples a
-- register at the edge, a delta cycle, a femtosecond and half a period later,
-- after a wait for the edge itself, and with two clocks; a clock pulse one
-- delta cycle wide, and data and clock written with and without a delay.
-- (Each clock is a process that makes a set number of edges: a clock that
-- runs for ever does not end in VHDL, see open/waits_free_clock_end.)
entity count is port (clk : in bit; n : out integer := 0); end;
architecture a of count is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= r + 1; end if; end process;
  n <= r;
end;

entity reg is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of reg is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= d; end if; end process;
  q <= r;
end;

entity attheedge is end;
architecture t of attheedge is
  signal clk : bit := '0'; signal n : integer := 0;
begin
  u : entity work.count port map (clk => clk, n => n);
  process begin for i in 1 to 4 loop clk <= not clk after 5 ns; wait for 5 ns; end loop; wait; end process;
  process begin
    report "at start clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 5 ns; report "at 5ns clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 0 fs; report "one delta later n " & integer'image(n);
    wait for 0 fs; report "two deltas later n " & integer'image(n);
    wait for 5 ns; report "at 10ns clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 5 ns; wait for 1 fs; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 5 ns; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " n " & integer'image(n);
    wait;
  end process;
end;

entity halfperiod is end;
architecture t of halfperiod is
  signal clk : bit := '0'; signal n : integer := 0;
begin
  u : entity work.count port map (clk => clk, n => n);
  process begin for i in 1 to 8 loop clk <= not clk after 5 ns; wait for 5 ns; end loop; wait; end process;
  process begin
    wait for 10 ns;
    for i in 1 to 4 loop report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " n " & integer'image(n); wait for 10 ns; end loop;
    wait;
  end process;
end;

entity awaitrising is end;
architecture t of awaitrising is
  signal clk : bit := '0'; signal n : integer := 0;
begin
  u : entity work.count port map (clk => clk, n => n);
  process begin for i in 1 to 5 loop clk <= not clk after 5 ns; wait for 5 ns; end loop; wait; end process;
  process begin
    wait until clk'event and clk = '1'; report "edge at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 0 fs; report "one delta later n " & integer'image(n);
    wait for 0 fs; report "two deltas later n " & integer'image(n);
    wait until clk'event and clk = '1'; report "edge at " & integer'image(now / 1 fs) & " n " & integer'image(n);
    wait until clk'event and clk = '1'; report "edge at " & integer'image(now / 1 fs) & " n " & integer'image(n);
    wait;
  end process;
end;

entity awaitfalling is end;
architecture t of awaitfalling is
  signal clk : bit := '0'; signal n : integer := 0;
begin
  u : entity work.count port map (clk => clk, n => n);
  process begin for i in 1 to 6 loop clk <= not clk after 5 ns; wait for 5 ns; end loop; wait; end process;
  process begin
    wait until clk'event and clk = '0'; report "fall at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " n " & integer'image(n);
    wait until clk'event and clk = '0'; report "fall at " & integer'image(now / 1 fs) & " n " & integer'image(n);
    wait on clk; report "change at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " n " & integer'image(n);
    wait on clk; report "change at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " n " & integer'image(n);
    wait;
  end process;
end;

entity writtenafteredge is end;
architecture t of writtenafteredge is
  signal clk : bit := '0'; signal d : integer := 1; signal q : integer := 0;
begin
  u : entity work.reg port map (clk => clk, d => d, q => q);
  process begin for i in 1 to 6 loop clk <= not clk after 5 ns; wait for 5 ns; end loop; wait; end process;
  process begin
    wait until clk'event and clk = '1'; d <= 2; report "edge 1 at " & integer'image(now / 1 fs) & " d " & integer'image(d) & " q " & integer'image(q);
    wait until clk'event and clk = '0'; report "fall 1 d " & integer'image(d) & " q " & integer'image(q);
    wait until clk'event and clk = '1'; d <= 3; report "edge 2 at " & integer'image(now / 1 fs) & " d " & integer'image(d) & " q " & integer'image(q);
    wait until clk'event and clk = '0'; report "fall 2 d " & integer'image(d) & " q " & integer'image(q);
    wait until clk'event and clk = '1'; wait until clk'event and clk = '0'; report "fall 3 d " & integer'image(d) & " q " & integer'image(q);
    wait;
  end process;
end;

entity loopclock is end;
architecture t of loopclock is
  signal clk : bit := '0'; signal n : integer := 0;
begin
  u : entity work.count port map (clk => clk, n => n);
  process begin for i in 1 to 3 loop clk <= '1'; wait for 2 ns; clk <= '0'; wait for 3 ns; end loop; wait; end process;
  process begin
    report "at start clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 0 fs; report "one delta in clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 0 fs; report "two deltas in clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 0 fs; report "three deltas in clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 2 ns; report "at 2ns clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 3 ns; report "at 5ns clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 1 fs; report "a femtosecond later clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 20 ns; report "at the end clk " & bit'image(clk) & " n " & integer'image(n);
    wait;
  end process;
end;

entity awaitcount is end;
architecture t of awaitcount is
  signal clk : bit := '0'; signal n : integer := 0;
begin
  u : entity work.count port map (clk => clk, n => n);
  process begin for i in 1 to 5 loop clk <= not clk after 5 ns; wait for 5 ns; end loop; wait; end process;
  process begin
    wait until n = 2; report "two at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " n " & integer'image(n);
    wait until n = 3 for 4 ns; report "timed out at " & integer'image(now / 1 fs) & " n " & integer'image(n);
    wait until n = 3 for 20 ns; report "three at " & integer'image(now / 1 fs) & " n " & integer'image(n);
    wait;
  end process;
end;

entity twoclocks is end;
architecture t of twoclocks is
  signal fast : bit := '0'; signal slow : bit := '0'; signal cnt : integer := 0; signal q : integer := 0;
begin
  c : entity work.count port map (clk => slow, n => cnt);
  r : entity work.reg port map (clk => fast, d => cnt, q => q);
  process begin for i in 1 to 12 loop fast <= not fast after 1 ns; wait for 1 ns; end loop; wait; end process;
  process begin for i in 1 to 4 loop slow <= not slow after 3 ns; wait for 3 ns; end loop; wait; end process;
  process begin
    wait for 2 ns; report "at 2ns slow count " & integer'image(cnt) & " taken " & integer'image(q);
    wait for 2 ns; report "at 4ns slow count " & integer'image(cnt) & " taken " & integer'image(q);
    wait for 2 ns; report "at 6ns slow count " & integer'image(cnt) & " taken " & integer'image(q);
    wait for 3 ns; report "at 9ns fast " & bit'image(fast) & " slow " & bit'image(slow) & " slow count " & integer'image(cnt) & " taken " & integer'image(q);
    wait for 1 ns; report "at 10ns slow count " & integer'image(cnt) & " taken " & integer'image(q);
    wait for 2 ns; report "at 12ns slow count " & integer'image(cnt) & " taken " & integer'image(q);
    wait;
  end process;
end;

entity deltapulse is end;
architecture t of deltapulse is
  signal clk : bit := '0'; signal d : integer := 5; signal q : integer := 0;
begin
  u : entity work.reg port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 0 fs; clk <= '0'; report "pulse up clk " & bit'image(clk) & " q " & integer'image(q);
    wait for 0 fs; report "pulse down clk " & bit'image(clk) & " q " & integer'image(q);
    wait for 0 fs; report "a delta later clk " & bit'image(clk) & " q " & integer'image(q);
    d <= 6; clk <= '1'; wait for 0 fs; clk <= '0'; wait for 0 fs; clk <= '1'; d <= 7; wait for 0 fs; clk <= '0';
    wait for 1 ns; report "two pulses q " & integer'image(q);
    wait;
  end process;
end;

entity delayeddata is end;
architecture t of delayeddata is
  signal clk : bit := '0'; signal d : integer := 1; signal q : integer := 0;
begin
  u : entity work.reg port map (clk => clk, d => d, q => q);
  process begin
    d <= 9 after 1 ns; wait for 1 ns; clk <= '1'; wait for 1 ns; report "data delayed, clock after the wait: q " & integer'image(q);
    clk <= '0'; wait for 1 ns;
    clk <= '1' after 1 ns; wait for 1 ns; d <= 4; wait for 1 ns; report "clock delayed, data after the wait: q " & integer'image(q);
    clk <= '0'; wait for 1 ns;
    clk <= '1' after 1 ns; d <= 3 after 1 ns; wait for 2 ns; report "both delayed: q " & integer'image(q);
    wait;
  end process;
end;

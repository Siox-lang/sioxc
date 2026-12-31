entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;

entity count is port (clk : in bit; n : out integer := 0); end;
architecture a of count is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= r + 1; end if; end process;
  n <= r;
end;

entity start is end;
architecture t of start is
  signal a : integer := 3; signal y : integer := 0;
begin
  u : entity work.inc port map (a => a, y => y);
  process begin
    report "at start y " & integer'image(y);
    wait for 0 fs; report "a delta later y " & integer'image(y);
    a <= 7; report "written a " & integer'image(a) & " y " & integer'image(y);
    wait for 1 ns; report "after 1ns a " & integer'image(a) & " y " & integer'image(y);
    wait;
  end process;
end;

entity pulse is end;
architecture t of pulse is
  signal p : bit := '0'; signal pulses : integer := 0;
begin
  u : entity work.count port map (clk => p, n => pulses);
  process begin
    wait for 1 ns; p <= '1'; p <= '0';
    wait for 1 ns; report "no wait between: " & integer'image(pulses);
    p <= '1'; wait for 1 ns; p <= '0';
    wait for 1 ns; report "a wait between: " & integer'image(pulses);
    wait;
  end process;
end;

entity cross is end;
architecture t of cross is
  signal x : integer := 0;
begin
  reader : process begin
    wait for 1 ns; report "reader sees " & integer'image(x);
    wait for 0 fs; report "a delta later " & integer'image(x);
    wait;
  end process;
  writer : process begin wait for 1 ns; x <= 1; wait; end process;
end;

entity timed is end;
architecture t of timed is
  signal clk : bit := '0'; signal n : integer := 0;
begin
  u : entity work.count port map (clk => clk, n => n);
  clk <= '1' after 1 ns;
  process begin
    wait for 1 ns; report "at the edge clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 0 fs; report "a delta later n " & integer'image(n);
    wait for 0 fs; report "two later n " & integer'image(n);
    wait;
  end process;
end;

entity held is end;
architecture t of held is
  signal n : integer := 5; signal m : integer := 5;
begin
  process begin wait until n = 5 for 10 ns; report "timed out at " & integer'image(now / 1 fs); wait; end process;
  process begin wait until m = 5; report "woken at " & integer'image(now / 1 fs) & " with " & integer'image(m); wait; end process;
  process begin wait for 3 ns; m <= 6; wait for 1 ns; m <= 5; wait; end process;
end;

entity own is end;
architecture t of own is
  signal s : integer := 0;
begin
  process
    variable v : integer := 0;
  begin
    s <= 5; v := 5; report "own s " & integer'image(s) & " v " & integer'image(v);
    s <= s + 1; v := v + 1; report "own s " & integer'image(s) & " v " & integer'image(v);
    wait for 0 ns; report "a delta later s " & integer'image(s) & " v " & integer'image(v);
    wait;
  end process;
end;

entity called is end;
architecture t of called is
  function twice (v : integer) return integer is begin return v * 2; end;
  signal v : integer := 3; signal y : integer := 0;
begin
  u : entity work.inc port map (a => twice(v), y => y);
  process begin
    wait for 1 ns; report "through the call y " & integer'image(y);
    v <= 5;
    wait for 1 ns; report "after the write y " & integer'image(y);
    wait;
  end process;
end;

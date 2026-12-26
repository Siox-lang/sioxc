-- Concurrent assignments in a design: how many delta cycles a chain takes, fan-out,
-- paths that meet again (a glitch within one time step and who sees it), and loops
-- through a second signal that settle. Every test watches delta by delta with `wait for 0 fs`.

entity chain is port (a : in integer; b : out integer := 0; c : out integer := 0; d : out integer := 0); end;
architecture x of chain is begin b <= a; c <= b; d <= c; end;

entity events is port (x : in integer; n : out integer := 0); end;
architecture x of events is begin
  process (x) begin if x'event then n <= n + 1; end if; end process;
end;

entity bitevents is port (x : in bit; n : out integer := 0); end;
architecture x of bitevents is begin
  process (x) begin if x'event then n <= n + 1; end if; end process;
end;

entity edges is port (x : in bit; n : out integer := 0); end;
architecture x of edges is begin
  process (x) begin if rising_edge(x) then n <= n + 1; end if; end process;
end;

entity chainsteps is end;
architecture t of chainsteps is
  signal a : integer := 0; signal b : integer := 0; signal c : integer := 0; signal d : integer := 0;
  function show (a, b, c, d : integer) return string is begin
    return " a " & integer'image(a) & " b " & integer'image(b) & " c " & integer'image(c) & " d " & integer'image(d);
  end;
begin
  u : entity work.chain port map (a => a, b => b, c => c, d => d);
  process begin
    wait for 1 ns; a <= 5; report "written" & show(a, b, c, d);
    wait for 0 fs; report "delta 1" & show(a, b, c, d);
    wait for 0 fs; report "delta 2" & show(a, b, c, d);
    wait for 0 fs; report "delta 3" & show(a, b, c, d);
    wait for 0 fs; report "delta 4" & show(a, b, c, d);
    wait;
  end process;
end;

entity chainatzero is end;
architecture t of chainatzero is
  signal a : integer := 3; signal b : integer := 0; signal c : integer := 0; signal d : integer := 0;
  function show (b, c, d : integer) return string is begin
    return " b " & integer'image(b) & " c " & integer'image(c) & " d " & integer'image(d);
  end;
begin
  u : entity work.chain port map (a => a, b => b, c => c, d => d);
  process begin
    report "start" & show(b, c, d);
    wait for 0 fs; report "delta 1" & show(b, c, d);
    wait for 0 fs; report "delta 2" & show(b, c, d);
    wait for 0 fs; report "delta 3" & show(b, c, d);
    wait for 0 fs; report "delta 4" & show(b, c, d);
    wait;
  end process;
end;

entity chaintrain is end;
architecture t of chaintrain is
  signal a : integer := 0; signal b : integer := 0; signal c : integer := 0; signal d : integer := 0;
  function show (a, b, c, d : integer) return string is begin
    return " a " & integer'image(a) & " b " & integer'image(b) & " c " & integer'image(c) & " d " & integer'image(d);
  end;
begin
  u : entity work.chain port map (a => a, b => b, c => c, d => d);
  process begin
    wait for 1 ns; a <= 1;
    wait for 0 fs; a <= 2; report "delta 1" & show(a, b, c, d);
    wait for 0 fs; report "delta 2" & show(a, b, c, d);
    wait for 0 fs; report "delta 3" & show(a, b, c, d);
    wait for 0 fs; report "delta 4" & show(a, b, c, d);
    wait for 0 fs; report "delta 5" & show(a, b, c, d);
    wait;
  end process;
end;

entity fan is port (a : in integer; p : out integer := 0; q : out integer := 0; r : out integer := 0); end;
architecture x of fan is begin p <= a + 1; q <= a * 2; r <= 0 - a; end;

entity fanout is end;
architecture t of fanout is
  signal a : integer := 0; signal p : integer := 0; signal q : integer := 0; signal r : integer := 0;
  function show (p, q, r : integer) return string is begin
    return " p " & integer'image(p) & " q " & integer'image(q) & " r " & integer'image(r);
  end;
begin
  u : entity work.fan port map (a => a, p => p, q => q, r => r);
  process begin
    report "start" & show(p, q, r);
    wait for 0 fs; report "delta 1" & show(p, q, r);
    wait for 1 ns; a <= 4;
    wait for 0 fs; report "delta 1" & show(p, q, r);
    wait for 0 fs; report "delta 2" & show(p, q, r);
    wait for 0 fs; report "delta 3" & show(p, q, r);
    wait;
  end process;
end;

entity hazard is port (a : in bit; n : out bit := '0'; y : out bit := '0'); end;
architecture x of hazard is begin n <= not a; y <= a and n; end;

entity glitch is end;
architecture t of glitch is
  signal a : bit := '0'; signal n : bit := '0'; signal y : bit := '0';
  signal events : integer := 0; signal edges : integer := 0;
  function show (n, y : bit; events, edges : integer) return string is begin
    return " n " & bit'image(n) & " y " & bit'image(y) & " events " & integer'image(events) & " edges " & integer'image(edges);
  end;
begin
  u : entity work.hazard port map (a => a, n => n, y => y);
  e : entity work.bitevents port map (x => y, n => events);
  r : entity work.edges port map (x => y, n => edges);
  process begin
    wait for 1 ns; report "before" & show(n, y, events, edges);
    a <= '1';
    wait for 0 fs; report "delta 1" & show(n, y, events, edges);
    wait for 0 fs; report "delta 2" & show(n, y, events, edges);
    wait for 0 fs; report "delta 3" & show(n, y, events, edges);
    wait for 0 fs; report "delta 4" & show(n, y, events, edges);
    wait for 1 ns; report "settled" & show(n, y, events, edges);
    a <= '0';
    wait for 1 ns; report "falling" & show(n, y, events, edges);
    wait;
  end process;
end;

entity late is port (a : in integer; b : out integer := 0; diff : out integer := 0); end;
architecture x of late is begin b <= a; diff <= a - b; end;

entity spike is end;
architecture t of spike is
  signal a : integer := 0; signal b : integer := 0; signal diff : integer := 0; signal events : integer := 0;
  function show (b, diff, events : integer) return string is begin
    return " b " & integer'image(b) & " diff " & integer'image(diff) & " events " & integer'image(events);
  end;
begin
  u : entity work.late port map (a => a, b => b, diff => diff);
  e : entity work.events port map (x => diff, n => events);
  process begin
    wait for 1 ns; a <= 5;
    wait for 0 fs; report "delta 1" & show(b, diff, events);
    wait for 0 fs; report "delta 2" & show(b, diff, events);
    wait for 0 fs; report "delta 3" & show(b, diff, events);
    wait for 0 fs; report "delta 4" & show(b, diff, events);
    wait for 1 ns; report "settled" & show(b, diff, events);
    wait;
  end process;
end;

entity even is port (a : in integer; y : out integer := 0); end;
architecture x of even is signal p : integer := 0; signal q : integer := 0;
begin p <= a; q <= a * 2; y <= p + q; end;

entity balanced is end;
architecture t of balanced is
  signal a : integer := 0; signal y : integer := 0; signal events : integer := 0;
begin
  u : entity work.even port map (a => a, y => y);
  e : entity work.events port map (x => y, n => events);
  process begin
    wait for 1 ns; a <= 7;
    wait for 0 fs; report "delta 1 y " & integer'image(y) & " events " & integer'image(events);
    wait for 0 fs; report "delta 2 y " & integer'image(y) & " events " & integer'image(events);
    wait for 0 fs; report "delta 3 y " & integer'image(y) & " events " & integer'image(events);
    wait for 0 fs; report "delta 4 y " & integer'image(y) & " events " & integer'image(events);
    wait for 1 ns; report "settled y " & integer'image(y) & " events " & integer'image(events);
    wait;
  end process;
end;

entity climb is port (a : in integer; y : out integer := 0); end;
architecture x of climb is signal m : integer := 0;
begin m <= y + 1 when y < a else y; y <= m; end;

entity loopsettles is end;
architecture t of loopsettles is
  signal a : integer := 0; signal y : integer := 0; signal events : integer := 0;
begin
  u : entity work.climb port map (a => a, y => y);
  e : entity work.events port map (x => y, n => events);
  process begin
    wait for 1 ns; a <= 3; report "written y " & integer'image(y);
    wait for 0 fs; report "delta 1 y " & integer'image(y);
    wait for 0 fs; report "delta 2 y " & integer'image(y);
    wait for 0 fs; report "delta 3 y " & integer'image(y);
    wait for 0 fs; report "delta 4 y " & integer'image(y);
    wait for 0 fs; report "delta 5 y " & integer'image(y);
    wait for 0 fs; report "delta 6 y " & integer'image(y);
    wait for 0 fs; report "delta 7 y " & integer'image(y);
    wait for 0 fs; report "delta 8 y " & integer'image(y) & " events " & integer'image(events);
    wait for 1 ns; report "settled y " & integer'image(y) & " events " & integer'image(events);
    wait;
  end process;
end;

entity nor_e is port (s : in bit; r : in bit; q : out bit := '0'; nq : out bit := '0'); end;
architecture x of nor_e is begin q <= not (r or nq); nq <= not (s or q); end;

entity latchloop is end;
architecture t of latchloop is
  signal s : bit := '0'; signal r : bit := '1'; signal q : bit := '0'; signal nq : bit := '0';
begin
  u : entity work.nor_e port map (s => s, r => r, q => q, nq => nq);
  process begin
    report "start q " & bit'image(q) & " nq " & bit'image(nq);
    wait for 0 fs; report "delta 1 q " & bit'image(q) & " nq " & bit'image(nq);
    wait for 0 fs; report "delta 2 q " & bit'image(q) & " nq " & bit'image(nq);
    wait for 1 ns; report "reset q " & bit'image(q) & " nq " & bit'image(nq);
    r <= '0'; s <= '1';
    wait for 0 fs; report "delta 1 q " & bit'image(q) & " nq " & bit'image(nq);
    wait for 0 fs; report "delta 2 q " & bit'image(q) & " nq " & bit'image(nq);
    wait for 0 fs; report "delta 3 q " & bit'image(q) & " nq " & bit'image(nq);
    wait for 1 ns; s <= '0';
    wait for 1 ns; report "held q " & bit'image(q) & " nq " & bit'image(nq);
    wait;
  end process;
end;

entity half is port (a : in integer; y : out integer := 0); end;
architecture x of half is begin y <= a / 2; end;

entity nochange is end;
architecture t of nochange is
  signal a : integer := 4; signal y : integer := 0; signal events : integer := 0;
begin
  u : entity work.half port map (a => a, y => y);
  e : entity work.events port map (x => y, n => events);
  process begin
    wait for 1 ns; report "a 4: y " & integer'image(y) & " events " & integer'image(events);
    a <= 5;
    wait for 1 ns; report "a 5: y " & integer'image(y) & " events " & integer'image(events);
    a <= 6;
    wait for 1 ns; report "a 6: y " & integer'image(y) & " events " & integer'image(events);
    wait;
  end process;
end;

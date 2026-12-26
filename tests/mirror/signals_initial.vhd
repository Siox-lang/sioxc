-- Initial values: what a signal and an output hold at time zero before anything ran,
-- after the first delta cycle and once the design settled; a concurrent assignment whose
-- result differs from the declared value of its target; inputs nothing is connected to;
-- which edges and events the initial evaluation gives.
package signals_initial_p is type mode is (idle, run, stop); end;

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

use work.signals_initial_p.all;
entity holds is port (y : out integer := 0; b : out bit := '0'; m : out mode := idle); end;
architecture x of holds is
  signal r : integer := 7; signal c : bit := '1'; signal s : mode := stop;
begin y <= r; b <= c; m <= s; end;

use work.signals_initial_p.all;
entity declaredvalues is end;
architecture t of declaredvalues is
  signal y : integer := 0; signal b : bit := '0'; signal m : mode := idle;
  function show (y : integer; b : bit; m : mode) return string is begin
    return " y " & integer'image(y) & " b " & bit'image(b) & " stop " & boolean'image(m = stop);
  end;
begin
  u : entity work.holds port map (y => y, b => b, m => m);
  process begin
    report "start" & show(y, b, m);
    wait for 0 fs; report "delta 1" & show(y, b, m);
    wait for 0 fs; report "delta 2" & show(y, b, m);
    wait for 1 ns; report "settled" & show(y, b, m);
    wait;
  end process;
end;

entity replaced is port (a : in integer; t : out integer := 0; y : out integer := 0); end;
architecture x of replaced is signal s : integer := 5;
begin s <= a + 1; t <= s; y <= s * 10; end;

entity overruledindesign is end;
architecture t of overruledindesign is
  signal a : integer := 1; signal t : integer := 0; signal y : integer := 0; signal events : integer := 0;
  function show (t, y, events : integer) return string is begin
    return " t " & integer'image(t) & " y " & integer'image(y) & " events " & integer'image(events);
  end;
begin
  u : entity work.replaced port map (a => a, t => t, y => y);
  e : entity work.events port map (x => t, n => events);
  process begin
    report "start" & show(t, y, events);
    wait for 0 fs; report "delta 1" & show(t, y, events);
    wait for 0 fs; report "delta 2" & show(t, y, events);
    wait for 0 fs; report "delta 3" & show(t, y, events);
    wait for 0 fs; report "delta 4" & show(t, y, events);
    wait for 1 ns; report "settled" & show(t, y, events);
    wait;
  end process;
end;

entity overruledintest is end;
architecture t of overruledintest is
  signal a : integer := 3; signal s : integer := 10; signal t : integer := 20;
begin
  s <= a + 1;
  t <= s + 1;
  process begin
    report "start s " & integer'image(s) & " t " & integer'image(t);
    wait for 0 fs; report "delta 1 s " & integer'image(s) & " t " & integer'image(t);
    wait for 0 fs; report "delta 2 s " & integer'image(s) & " t " & integer'image(t);
    wait for 0 fs; report "delta 3 s " & integer'image(s) & " t " & integer'image(t);
    wait;
  end process;
end;

entity twice is port (a : in integer; same : out integer := 0; other : out integer := 0); end;
architecture x of twice is begin same <= a * 2; other <= a * 2 + 1; end;

entity eventatzero is end;
architecture t of eventatzero is
  signal a : integer := 0; signal same : integer := 0; signal other : integer := 0;
  signal nsame : integer := 0; signal nother : integer := 0;
  function show (same, other, nsame, nother : integer) return string is begin
    return " same " & integer'image(same) & " other " & integer'image(other)
      & " events " & integer'image(nsame) & " " & integer'image(nother);
  end;
begin
  u : entity work.twice port map (a => a, same => same, other => other);
  e1 : entity work.events port map (x => same, n => nsame);
  e2 : entity work.events port map (x => other, n => nother);
  process begin
    report "start" & show(same, other, nsame, nother);
    wait for 0 fs; report "delta 1" & show(same, other, nsame, nother);
    wait for 0 fs; report "delta 2" & show(same, other, nsame, nother);
    wait for 1 ns; report "settled" & show(same, other, nsame, nother);
    wait;
  end process;
end;

entity highatzero is end;
architecture t of highatzero is
  signal clk : bit := '1'; signal n : integer := 0; signal events : integer := 0;
begin
  u : entity work.edges port map (x => clk, n => n);
  e : entity work.bitevents port map (x => clk, n => events);
  process begin
    report "start n " & integer'image(n) & " events " & integer'image(events);
    wait for 0 fs; report "delta 1 n " & integer'image(n) & " events " & integer'image(events);
    wait for 1 ns; report "settled n " & integer'image(n) & " events " & integer'image(events);
    clk <= '0';
    wait for 1 ns; clk <= '1';
    wait for 1 ns; report "after an edge n " & integer'image(n) & " events " & integer'image(events);
    wait;
  end process;
end;

entity ones is port (a : in bit; y : out bit := '0'); end;
architecture x of ones is begin y <= not a; end;

entity risesatzero is end;
architecture t of risesatzero is
  signal a : bit := '0'; signal clk : bit := '0'; signal n : integer := 0; signal events : integer := 0;
  function show (clk : bit; n, events : integer) return string is begin
    return " clk " & bit'image(clk) & " n " & integer'image(n) & " events " & integer'image(events);
  end;
begin
  g : entity work.ones port map (a => a, y => clk);
  u : entity work.edges port map (x => clk, n => n);
  e : entity work.bitevents port map (x => clk, n => events);
  process begin
    report "start" & show(clk, n, events);
    wait for 0 fs; report "delta 1" & show(clk, n, events);
    wait for 0 fs; report "delta 2" & show(clk, n, events);
    wait for 0 fs; report "delta 3" & show(clk, n, events);
    wait for 1 ns; report "settled" & show(clk, n, events);
    wait;
  end process;
end;

entity reg is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture x of reg is signal r : integer := 6;
begin
  process (clk) begin if rising_edge(clk) then r <= d; end if; end process;
  q <= r;
end;

entity registerstart is end;
architecture t of registerstart is
  signal clk : bit := '0'; signal d : integer := 2; signal q : integer := 0;
begin
  u : entity work.reg port map (clk => clk, d => d, q => q);
  process begin
    report "start q " & integer'image(q);
    wait for 0 fs; report "delta 1 q " & integer'image(q);
    wait for 1 ns; report "no edge yet q " & integer'image(q);
    clk <= '1';
    wait for 0 fs; report "edge delta 1 q " & integer'image(q);
    wait for 0 fs; report "edge delta 2 q " & integer'image(q);
    wait for 0 fs; report "edge delta 3 q " & integer'image(q);
    wait;
  end process;
end;

entity sum is port (a : in integer; b : in integer; y : out integer := 0); end;
architecture x of sum is begin
  process (a, b) begin y <= a + b; end process;
end;

entity processatzero is end;
architecture t of processatzero is
  signal a : integer := 2; signal b : integer := 3; signal y : integer := 0;
begin
  u : entity work.sum port map (a => a, b => b, y => y);
  process begin
    report "start y " & integer'image(y);
    wait for 0 fs; report "delta 1 y " & integer'image(y);
    a <= 10;
    wait for 0 fs; report "written, delta 1 y " & integer'image(y);
    wait for 0 fs; report "written, delta 2 y " & integer'image(y);
    wait;
  end process;
end;

entity loose is
  port (a : in integer := 0; b : in bit := '0'; k : in integer; y : out integer := 0; z : out bit := '0');
end;
architecture x of loose is begin y <= a + k; z <= not b; end;

entity openinput is end;
architecture t of openinput is
  signal k : integer := 4; signal y : integer := 0; signal z : bit := '0';
begin
  u : entity work.loose port map (k => k, y => y, z => z);
  process begin
    report "start y " & integer'image(y) & " z " & bit'image(z);
    wait for 0 fs; report "delta 1 y " & integer'image(y) & " z " & bit'image(z);
    wait for 1 ns; k <= 9;
    wait for 1 ns; report "settled y " & integer'image(y) & " z " & bit'image(z);
    wait;
  end process;
end;

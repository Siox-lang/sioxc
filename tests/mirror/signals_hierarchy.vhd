-- Ports and hierarchy: a port is the same signal as its actual, so readers at every level
-- see a change in the same delta cycle, in and out; a concurrent assignment at a level and
-- an expression in a connection each cost one delta cycle; an output's start value wins
-- over the value its actual is declared with.

entity events is port (x : in integer; n : out integer := 0); end;
architecture x of events is begin
  process (x) begin if x'event then n <= n + 1; end if; end process;
end;

entity leaf is port (x : in integer; y : out integer := 0); end;
architecture a of leaf is begin y <= x + 1; end;

entity mid is port (x : in integer; y : out integer := 0); end;
architecture a of mid is begin l : entity work.leaf port map (x => x, y => y); end;

entity top is port (x : in integer; y : out integer := 0); end;
architecture a of top is begin m : entity work.mid port map (x => x, y => y); end;

entity nodeltaatports is end;
architecture t of nodeltaatports is
  signal x : integer := 0; signal y0 : integer := 0; signal y1 : integer := 0; signal y2 : integer := 0;
  function show (y0, y1, y2 : integer) return string is begin
    return " " & integer'image(y0) & " " & integer'image(y1) & " " & integer'image(y2);
  end;
begin
  a : entity work.leaf port map (x => x, y => y0);
  b : entity work.mid port map (x => x, y => y1);
  c : entity work.top port map (x => x, y => y2);
  process begin
    report "start" & show(y0, y1, y2);
    wait for 0 fs; report "delta 1" & show(y0, y1, y2);
    wait for 1 ns; x <= 4;
    wait for 0 fs; report "written, delta 1" & show(y0, y1, y2);
    wait for 0 fs; report "written, delta 2" & show(y0, y1, y2);
    wait for 0 fs; report "written, delta 3" & show(y0, y1, y2);
    wait;
  end process;
end;

entity midcopy is port (x : in integer; y : out integer := 0); end;
architecture a of midcopy is
  signal xi : integer := 0; signal yi : integer := 0;
begin
  xi <= x; y <= yi;
  l : entity work.leaf port map (x => xi, y => yi);
end;

entity topcopy is port (x : in integer; y : out integer := 0); end;
architecture a of topcopy is
  signal xi : integer := 0; signal yi : integer := 0;
begin
  xi <= x; y <= yi;
  m : entity work.midcopy port map (x => xi, y => yi);
end;

entity deltaforacopy is end;
architecture t of deltaforacopy is
  signal x : integer := 0; signal y0 : integer := 0; signal y2 : integer := 0;
begin
  a : entity work.leaf port map (x => x, y => y0);
  c : entity work.topcopy port map (x => x, y => y2);
  process begin
    wait for 1 ns; x <= 4;
    wait for 0 fs; report "delta 1 " & integer'image(y0) & " " & integer'image(y2);
    wait for 0 fs; report "delta 2 " & integer'image(y0) & " " & integer'image(y2);
    wait for 0 fs; report "delta 3 " & integer'image(y0) & " " & integer'image(y2);
    wait for 0 fs; report "delta 4 " & integer'image(y0) & " " & integer'image(y2);
    wait for 0 fs; report "delta 5 " & integer'image(y0) & " " & integer'image(y2);
    wait for 0 fs; report "delta 6 " & integer'image(y0) & " " & integer'image(y2);
    wait for 0 fs; report "delta 7 " & integer'image(y0) & " " & integer'image(y2);
    wait;
  end process;
end;

entity taker is port (x : in integer; mark : in integer; seen : out integer := 0; was : out integer := 0); end;
architecture a of taker is begin
  process (x) begin if x'event then seen <= mark; was <= x'last_value; end if; end process;
end;

entity takermid is port (x : in integer; mark : in integer; seen : out integer := 0; was : out integer := 0); end;
architecture a of takermid is begin
  t : entity work.taker port map (x => x, mark => mark, seen => seen, was => was);
end;

entity takertop is port (x : in integer; mark : in integer; seen : out integer := 0; was : out integer := 0); end;
architecture a of takertop is begin
  t : entity work.takermid port map (x => x, mark => mark, seen => seen, was => was);
end;

entity readerstogether is end;
architecture t of readerstogether is
  signal x : integer := 1; signal mark : integer := 10;
  signal s0 : integer := 0; signal s1 : integer := 0; signal s2 : integer := 0;
  signal w0 : integer := 0; signal w1 : integer := 0; signal w2 : integer := 0;
  function show (s0, s1, s2, w0, w1, w2 : integer) return string is begin
    return "seen " & integer'image(s0) & " " & integer'image(s1) & " " & integer'image(s2)
      & " was " & integer'image(w0) & " " & integer'image(w1) & " " & integer'image(w2);
  end;
begin
  a : entity work.taker port map (x => x, mark => mark, seen => s0, was => w0);
  b : entity work.takermid port map (x => x, mark => mark, seen => s1, was => w1);
  c : entity work.takertop port map (x => x, mark => mark, seen => s2, was => w2);
  process begin
    wait for 1 ns; x <= 2; wait for 0 fs; mark <= 20;
    wait for 0 fs; report show(s0, s1, s2, w0, w1, w2);
    wait for 1 ns; mark <= 30; x <= 3;
    wait for 0 fs; wait for 0 fs; report show(s0, s1, s2, w0, w1, w2);
    wait for 1 ns; x <= 4; x <= 3; mark <= 40;
    wait for 1 ns; report show(s0, s1, s2, w0, w1, w2);
    wait;
  end process;
end;

entity outputtoall is end;
architecture t of outputtoall is
  signal x : integer := 0; signal y : integer := 0; signal mark : integer := 10;
  signal s0 : integer := 0; signal s2 : integer := 0; signal w0 : integer := 0; signal w2 : integer := 0;
begin
  maker : entity work.top port map (x => x, y => y);
  near : entity work.taker port map (x => y, mark => mark, seen => s0, was => w0);
  far : entity work.takertop port map (x => y, mark => mark, seen => s2, was => w2);
  process begin
    wait for 1 ns; x <= 6;
    wait for 0 fs; mark <= 20; report "delta 1 y " & integer'image(y) & " event " & boolean'image(y'event);
    wait for 0 fs; mark <= 30; report "delta 2 y " & integer'image(y) & " event " & boolean'image(y'event);
    wait for 0 fs; mark <= 40; report "delta 3 y " & integer'image(y) & " seen " & integer'image(s0) & " " & integer'image(s2)
      & " was " & integer'image(w0) & " " & integer'image(w2);
    wait for 1 ns; report "settled seen " & integer'image(s0) & " " & integer'image(s2)
      & " was " & integer'image(w0) & " " & integer'image(w2);
    wait;
  end process;
end;

entity inv is port (x : in bit; y : out bit := '0'; n : out integer := 0); end;
architecture a of inv is begin
  y <= not x;
  process (x) begin if x'event then n <= n + 1; end if; end process;
end;

entity expressionatport is end;
architecture t of expressionatport is
  signal c : bit := '0'; signal plain : bit := '0'; signal expr : bit := '0';
  signal np : integer := 0; signal ne : integer := 0;
  function show (plain : bit; np : integer; expr : bit; ne : integer) return string is begin
    return " plain " & bit'image(plain) & " " & integer'image(np) & " expr " & bit'image(expr) & " " & integer'image(ne);
  end;
begin
  a : entity work.inv port map (x => c, y => plain, n => np);
  b : entity work.inv port map (x => not c, y => expr, n => ne);
  process begin
    report "start" & show(plain, np, expr, ne);
    wait for 0 fs; report "delta 1" & show(plain, np, expr, ne);
    wait for 0 fs; report "delta 2" & show(plain, np, expr, ne);
    wait for 0 fs; report "delta 3" & show(plain, np, expr, ne);
    wait for 1 ns; c <= '1';
    wait for 0 fs; report "written, delta 1" & show(plain, np, expr, ne);
    wait for 0 fs; report "written, delta 2" & show(plain, np, expr, ne);
    wait for 0 fs; report "written, delta 3" & show(plain, np, expr, ne);
    wait for 0 fs; report "written, delta 4" & show(plain, np, expr, ne);
    wait;
  end process;
end;

entity actualdeclared is end;
architecture t of actualdeclared is
  signal a : integer := 8; signal b : integer := 3; signal same : integer := 9; signal other : integer := 9;
  signal nsame : integer := 0; signal nother : integer := 0;
  function show (same, other, nsame, nother : integer) return string is begin
    return " same " & integer'image(same) & " other " & integer'image(other)
      & " events " & integer'image(nsame) & " " & integer'image(nother);
  end;
begin
  u1 : entity work.leaf port map (x => a, y => same);
  u2 : entity work.leaf port map (x => b, y => other);
  e1 : entity work.events port map (x => same, n => nsame);
  e2 : entity work.events port map (x => other, n => nother);
  process begin
    report "start same " & integer'image(same) & " other " & integer'image(other);
    wait for 0 fs; report "delta 1" & show(same, other, nsame, nother);
    wait for 0 fs; report "delta 2" & show(same, other, nsame, nother);
    wait for 1 ns; report "settled" & show(same, other, nsame, nother);
    wait;
  end process;
end;

entity echo is port (a : in integer; y : out integer := 0; twice : out integer := 0); end;
architecture x of echo is begin y <= a + 1; twice <= y * 2; end;

entity outputreadinside is end;
architecture t of outputreadinside is
  signal a : integer := 0; signal y : integer := 0; signal twice : integer := 0;
begin
  u : entity work.echo port map (a => a, y => y, twice => twice);
  process begin
    report "start y " & integer'image(y) & " twice " & integer'image(twice);
    wait for 0 fs; report "delta 1 y " & integer'image(y) & " twice " & integer'image(twice);
    wait for 0 fs; report "delta 2 y " & integer'image(y) & " twice " & integer'image(twice);
    wait for 1 ns; a <= 4;
    wait for 0 fs; report "written, delta 1 y " & integer'image(y) & " twice " & integer'image(twice);
    wait for 0 fs; report "written, delta 2 y " & integer'image(y) & " twice " & integer'image(twice);
    wait for 0 fs; report "written, delta 3 y " & integer'image(y) & " twice " & integer'image(twice);
    wait;
  end process;
end;

entity reg is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture x of reg is begin
  process (clk) begin if rising_edge(clk) then q <= d; end if; end process;
end;

entity regmid is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture x of regmid is begin r : entity work.reg port map (clk => clk, d => d, q => q); end;

entity regtop is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture x of regtop is begin r : entity work.regmid port map (clk => clk, d => d, q => q); end;

entity clockdowntwolevels is end;
architecture t of clockdowntwolevels is
  signal clk : bit := '0'; signal d : integer := 7;
  signal q1 : integer := 0; signal q2 : integer := 0; signal q3 : integer := 0;
  function show (q1, q2, q3 : integer) return string is begin
    return " q " & integer'image(q1) & " " & integer'image(q2) & " " & integer'image(q3);
  end;
begin
  r1 : entity work.reg port map (clk => clk, d => d, q => q1);
  r2 : entity work.regtop port map (clk => clk, d => q1, q => q2);
  r3 : entity work.reg port map (clk => clk, d => q2, q => q3);
  process begin
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "edge 1, delta 1" & show(q1, q2, q3);
    wait for 0 fs; report "edge 1, delta 2" & show(q1, q2, q3);
    wait for 1 ns; report "edge 1" & show(q1, q2, q3);
    clk <= '0'; d <= 8; wait for 1 ns; clk <= '1';
    wait for 1 ns; report "edge 2" & show(q1, q2, q3);
    clk <= '0'; wait for 1 ns; clk <= '1';
    wait for 1 ns; report "edge 3" & show(q1, q2, q3);
    wait;
  end process;
end;

entity hazard is port (a : in bit; y : out bit := '0'); end;
architecture x of hazard is
  signal n : bit := '1';
begin n <= not a; y <= a and n; end;

entity glitchcrossesport is end;
architecture t of glitchcrossesport is
  signal a : bit := '0'; signal y : bit := '0';
begin
  u : entity work.hazard port map (a => a, y => y);
  process begin wait for 1 ns; a <= '1'; wait for 1 ns; a <= '0'; wait for 1 ns; a <= '1'; wait; end process;
  process begin
    wait until rising_edge(y); report "rose at " & integer'image(now / 1 fs) & " y " & bit'image(y);
    wait for 0 fs; report "a delta later y " & bit'image(y) & " falling " & boolean'image(falling_edge(y));
    wait until y = '1'; report "high again at " & integer'image(now / 1 fs);
    wait until y = '0'; report "low at " & integer'image(now / 1 fs) & " event " & boolean'image(y'event);
    wait;
  end process;
end;

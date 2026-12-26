-- A signal against a variable: what a process reads after its own write, what another
-- process and the design read, in a test and in a hardware process.

entity readafterwrite is end;
architecture t of readafterwrite is
  signal s : integer := 1; signal seen : integer := 0;
begin
  process
    variable v : integer := 1;
  begin
    s <= 5; v := 5; report "written s " & integer'image(s) & " v " & integer'image(v);
    s <= s + 1; v := v + 1; report "again s " & integer'image(s) & " v " & integer'image(v);
    wait for 0 fs; report "delta 1 s " & integer'image(s) & " v " & integer'image(v);
    s <= s + 1; v := v + 1; report "third s " & integer'image(s) & " v " & integer'image(v);
    wait for 0 fs; report "delta 2 s " & integer'image(s) & " v " & integer'image(v) & " seen " & integer'image(seen);
    wait for 0 fs; report "delta 3 s " & integer'image(s) & " v " & integer'image(v) & " seen " & integer'image(seen);
    wait;
  end process;
  process begin wait on s; seen <= s; wait on s; seen <= seen * 10 + s; wait; end process;
end;

entity twoincrements is end;
architecture t of twoincrements is
  signal s : integer := 0; signal copy : integer := 0;
begin
  copy <= s;
  process
    variable v : integer := 0;
  begin
    wait for 1 ns;
    s <= s + 1; s <= s + 1; v := v + 1; v := v + 1;
    wait for 1 ns; report "first round s " & integer'image(s) & " v " & integer'image(v) & " copy " & integer'image(copy);
    s <= s + 1; wait for 0 fs; s <= s + 1; v := v + 1; v := v + 1;
    wait for 1 ns; report "second round s " & integer'image(s) & " v " & integer'image(v) & " copy " & integer'image(copy);
    wait;
  end process;
end;

entity valueatassignment is end;
architecture t of valueatassignment is
  signal s : integer := 0; signal t : integer := 0; signal both : integer := 0;
begin
  both <= s * 100 + t;
  process
    variable v : integer := 3;
  begin
    s <= v; v := v + 4; t <= v; v := 50;
    report "before the wait s " & integer'image(s) & " t " & integer'image(t) & " v " & integer'image(v);
    wait for 0 fs; report "delta 1 s " & integer'image(s) & " t " & integer'image(t) & " v " & integer'image(v) & " both " & integer'image(both);
    wait for 0 fs; report "delta 2 s " & integer'image(s) & " t " & integer'image(t) & " v " & integer'image(v) & " both " & integer'image(both);
    wait;
  end process;
end;

entity exchange is end;
architecture t of exchange is
  signal p : integer := 1; signal q : integer := 2;
begin
  one : process begin
    wait for 1 ns; p <= q; report "one wrote, p " & integer'image(p) & " q " & integer'image(q);
    wait for 0 fs; report "one a delta later, p " & integer'image(p) & " q " & integer'image(q);
    wait;
  end process;
  two : process begin
    wait for 1 ns; q <= p; report "two wrote, p " & integer'image(p) & " q " & integer'image(q);
    wait for 0 fs; report "two a delta later, p " & integer'image(p) & " q " & integer'image(q);
    wait;
  end process;
end;

entity mixed is port (a : in integer; byvar : out integer := 0; bysig : out integer := 0); end;
architecture x of mixed is
  signal s : integer := 0;
begin
  process (a, s)
    variable v : integer;
  begin
    v := a + 1;
    s <= a + 1;
    byvar <= v * 2;
    bysig <= s * 2;
  end process;
end;

entity localindesign is end;
architecture t of localindesign is
  signal a : integer := 0; signal byvar : integer := 0; signal bysig : integer := 0;
begin
  u : entity work.mixed port map (a => a, byvar => byvar, bysig => bysig);
  process begin
    wait for 1 ns; report "before byvar " & integer'image(byvar) & " bysig " & integer'image(bysig);
    a <= 4;
    wait for 0 fs; report "delta 1 byvar " & integer'image(byvar) & " bysig " & integer'image(bysig);
    wait for 0 fs; report "delta 2 byvar " & integer'image(byvar) & " bysig " & integer'image(bysig);
    wait for 0 fs; report "delta 3 byvar " & integer'image(byvar) & " bysig " & integer'image(bysig);
    wait for 0 fs; report "delta 4 byvar " & integer'image(byvar) & " bysig " & integer'image(bysig);
    wait;
  end process;
end;

entity swap is
  port (clk : in bit; a : out integer := 0; b : out integer := 0; c : out integer := 0; d : out integer := 0);
end;
architecture x of swap is
  signal ra : integer := 1; signal rb : integer := 2; signal rc : integer := 1; signal rd : integer := 2;
begin
  process (clk) begin if rising_edge(clk) then ra <= rb; rb <= ra; end if; end process;
  process (clk)
    variable v : integer;
  begin
    if rising_edge(clk) then v := rd; rc <= v; rd <= v; end if;
  end process;
  a <= ra; b <= rb; c <= rc; d <= rd;
end;

entity swapatedge is end;
architecture t of swapatedge is
  signal clk : bit := '0'; signal a : integer := 0; signal b : integer := 0; signal c : integer := 0; signal d : integer := 0;
  function show (a, b, c, d : integer) return string is begin
    return " a " & integer'image(a) & " b " & integer'image(b) & " c " & integer'image(c) & " d " & integer'image(d);
  end;
begin
  u : entity work.swap port map (clk => clk, a => a, b => b, c => c, d => d);
  process begin
    wait for 1 ns; report "before" & show(a, b, c, d);
    clk <= '1';
    wait for 0 fs; report "delta 1" & show(a, b, c, d);
    wait for 0 fs; report "delta 2" & show(a, b, c, d);
    wait for 0 fs; report "delta 3" & show(a, b, c, d);
    wait for 1 ns; clk <= '0'; wait for 1 ns; clk <= '1';
    wait for 1 ns; report "second edge" & show(a, b, c, d);
    wait;
  end process;
end;

entity shift is port (clk : in bit; d : in integer; slow : out integer := 0; fast : out integer := 0); end;
architecture x of shift is
  signal s1 : integer := 0; signal s2 : integer := 0;
begin
  process (clk) begin if rising_edge(clk) then s1 <= d; s2 <= s1; slow <= s2; end if; end process;
  process (clk)
    variable v1 : integer; variable v2 : integer;
  begin
    if rising_edge(clk) then v1 := d; v2 := v1; fast <= v2; end if;
  end process;
end;

entity shiftorfall is end;
architecture t of shiftorfall is
  signal clk : bit := '0'; signal d : integer := 9; signal slow : integer := 0; signal fast : integer := 0;
begin
  u : entity work.shift port map (clk => clk, d => d, slow => slow, fast => fast);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 1 slow " & integer'image(slow) & " fast " & integer'image(fast);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 2 slow " & integer'image(slow) & " fast " & integer'image(fast);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 3 slow " & integer'image(slow) & " fast " & integer'image(fast);
    wait;
  end process;
end;

entity plus is port (a : in integer; y : out integer := 0); end;
architecture x of plus is begin y <= a + 1; end;

entity designreads is end;
architecture t of designreads is
  signal x : integer := 0; signal y : integer := 0;
begin
  u : entity work.plus port map (a => x, y => y);
  process
    variable v : integer := 0;
  begin
    wait for 1 ns;
    x <= 10; v := 10; report "written x " & integer'image(x) & " v " & integer'image(v) & " y " & integer'image(y);
    x <= 20; v := 20; report "again x " & integer'image(x) & " v " & integer'image(v) & " y " & integer'image(y);
    wait for 0 fs; report "delta 1 x " & integer'image(x) & " v " & integer'image(v) & " y " & integer'image(y);
    wait for 0 fs; report "delta 2 x " & integer'image(x) & " v " & integer'image(v) & " y " & integer'image(y);
    wait;
  end process;
end;

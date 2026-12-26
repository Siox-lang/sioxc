-- What wakes a hardware process: any signal it reads; the clock alone when it reads the
-- rest inside `if rising_edge(clk)`; a signal read outside that `if` as well; a process with
-- an `if` on `x'event`; a level-sensitive latch and an asynchronous reset.

entity sum3 is port (a : in integer; b : in integer; c : in integer; y : out integer := 0); end;
architecture x of sum3 is begin
  process (a, b, c) begin y <= a + b * 10 + c * 100; end process;
end;

entity anyofthree is end;
architecture t of anyofthree is
  signal a : integer := 1; signal b : integer := 2; signal c : integer := 3; signal y : integer := 0;
begin
  u : entity work.sum3 port map (a => a, b => b, c => c, y => y);
  process begin
    report "start y " & integer'image(y);
    wait for 0 fs; report "delta 1 y " & integer'image(y);
    wait for 1 ns; a <= 4; wait for 0 fs; wait for 0 fs; report "a written, delta 2 y " & integer'image(y);
    b <= 5; wait for 0 fs; wait for 0 fs; report "b written, delta 2 y " & integer'image(y);
    c <= 6; wait for 0 fs; report "c written, delta 1 y " & integer'image(y);
    wait for 0 fs; report "c written, delta 2 y " & integer'image(y);
    wait;
  end process;
end;

entity wakes is port (a : in integer; b : in integer; n : out integer := 0); end;
architecture x of wakes is begin
  process (a, b) begin if a'event or b'event then n <= n + 1; end if; end process;
end;

entity onerunfortwo is end;
architecture t of onerunfortwo is
  signal a : integer := 0; signal b : integer := 0; signal n : integer := 0;
begin
  u : entity work.wakes port map (a => a, b => b, n => n);
  process begin
    wait for 1 ns; report "at first n " & integer'image(n);
    a <= 1; b <= 1;
    wait for 1 ns; report "both in one delta n " & integer'image(n);
    a <= 2; wait for 0 fs; b <= 2;
    wait for 1 ns; report "a delta apart n " & integer'image(n);
    a <= 2; b <= 2;
    wait for 1 ns; report "the same values n " & integer'image(n);
    wait;
  end process;
end;

entity reg is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture x of reg is begin
  process (clk) begin if rising_edge(clk) then q <= d; end if; end process;
end;

entity clockalone is end;
architecture t of clockalone is
  signal clk : bit := '0'; signal d : integer := 1; signal q : integer := 0;
begin
  u : entity work.reg port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; report "no edge q " & integer'image(q);
    clk <= '1'; d <= 2;
    wait for 0 fs; report "edge, delta 1 q " & integer'image(q);
    wait for 0 fs; report "edge, delta 2 q " & integer'image(q);
    wait for 1 ns; d <= 3;
    wait for 1 ns; report "data while high q " & integer'image(q);
    clk <= '0'; d <= 4;
    wait for 1 ns; report "falling q " & integer'image(q);
    clk <= '1';
    wait for 1 ns; report "next edge q " & integer'image(q);
    wait;
  end process;
end;

entity regandwire is
  port (clk : in bit; d : in integer; e : in integer; q : out integer := 0; y : out integer := 0);
end;
architecture x of regandwire is begin
  process (clk, e) begin
    if rising_edge(clk) then q <= d; end if;
    y <= e + 1;
  end process;
end;

entity readsoutside is end;
architecture t of readsoutside is
  signal clk : bit := '0'; signal d : integer := 1; signal e : integer := 10;
  signal q : integer := 0; signal y : integer := 0;
  function show (q, y : integer) return string is begin
    return " q " & integer'image(q) & " y " & integer'image(y);
  end;
begin
  u : entity work.regandwire port map (clk => clk, d => d, e => e, q => q, y => y);
  process begin
    report "start" & show(q, y);
    wait for 0 fs; report "delta 1" & show(q, y);
    wait for 1 ns; e <= 20;
    wait for 1 ns; report "e changed, clock low" & show(q, y);
    clk <= '1';
    wait for 1 ns; report "edge" & show(q, y);
    d <= 2; e <= 30;
    wait for 1 ns; report "e and d changed, clock high" & show(q, y);
    clk <= '0'; e <= 40;
    wait for 1 ns; report "falling with e" & show(q, y);
    clk <= '1'; e <= 50;
    wait for 0 fs; wait for 0 fs; report "edge with e, delta 2" & show(q, y);
    wait;
  end process;
end;

entity onevent is
  port (x : in integer; gated : out integer := 0; plain : out integer := 0; n : out integer := 0);
end;
architecture x of onevent is begin
  process (x) begin if x'event then gated <= x * 2; n <= n + 1; end if; end process;
  plain <= x * 2;
end;

entity guardedbyevent is end;
architecture t of guardedbyevent is
  signal x : integer := 3; signal gated : integer := 0; signal plain : integer := 0; signal n : integer := 0;
  function show (gated, plain, n : integer) return string is begin
    return " gated " & integer'image(gated) & " plain " & integer'image(plain) & " n " & integer'image(n);
  end;
begin
  u : entity work.onevent port map (x => x, gated => gated, plain => plain, n => n);
  process begin
    wait for 1 ns; report "at first" & show(gated, plain, n);
    x <= 5;
    wait for 0 fs; report "delta 1" & show(gated, plain, n);
    wait for 0 fs; report "delta 2" & show(gated, plain, n);
    wait for 1 ns; x <= 1;
    wait for 1 ns; report "down" & show(gated, plain, n);
    x <= 1;
    wait for 1 ns; report "the same" & show(gated, plain, n);
    wait;
  end process;
end;

entity bothedges is
  port (clk : in bit; ups : out integer := 0; downs : out integer := 0; any : out integer := 0);
end;
architecture x of bothedges is begin
  process (clk) begin
    if rising_edge(clk) then ups <= ups + 1; end if;
    if falling_edge(clk) then downs <= downs + 1; end if;
    if clk'event then any <= any + 1; end if;
  end process;
end;

entity eachedge is end;
architecture t of eachedge is
  signal clk : bit := '1'; signal ups : integer := 0; signal downs : integer := 0; signal any : integer := 0;
  function show (ups, downs, any : integer) return string is begin
    return ": ups " & integer'image(ups) & " downs " & integer'image(downs) & " any " & integer'image(any);
  end;
begin
  u : entity work.bothedges port map (clk => clk, ups => ups, downs => downs, any => any);
  process begin
    wait for 1 ns; report "declared high" & show(ups, downs, any);
    clk <= '0'; wait for 1 ns; report "fell" & show(ups, downs, any);
    clk <= '1'; wait for 1 ns; report "rose" & show(ups, downs, any);
    clk <= '0'; clk <= '1'; wait for 1 ns; report "no pulse" & show(ups, downs, any);
    clk <= '0'; wait for 0 fs; clk <= '1'; wait for 1 ns; report "a delta wide" & show(ups, downs, any);
    wait;
  end process;
end;

entity latch is port (en : in bit; d : in integer; q : out integer := 0); end;
architecture x of latch is begin
  process (en, d) begin if en = '1' then q <= d; end if; end process;
end;

entity latchholds is end;
architecture t of latchholds is
  signal en : bit := '0'; signal d : integer := 7; signal q : integer := 0;
begin
  u : entity work.latch port map (en => en, d => d, q => q);
  process begin
    wait for 1 ns; report "closed q " & integer'image(q);
    en <= '1'; wait for 0 fs; report "opened, delta 1 q " & integer'image(q);
    wait for 0 fs; report "opened, delta 2 q " & integer'image(q);
    d <= 8; wait for 1 ns; report "open, data changed q " & integer'image(q);
    en <= '0'; d <= 9; wait for 1 ns; report "closed with new data q " & integer'image(q);
    d <= 10; wait for 1 ns; report "closed q " & integer'image(q);
    wait;
  end process;
end;

entity asyncreg is port (clk : in bit; rst : in bit; d : in integer; q : out integer := 0); end;
architecture x of asyncreg is begin
  process (rst, clk) begin
    if rst = '1' then q <= 0; elsif rising_edge(clk) then q <= d; end if;
  end process;
end;

entity resetatonce is end;
architecture t of resetatonce is
  signal clk : bit := '0'; signal rst : bit := '0'; signal d : integer := 5; signal q : integer := 0;
begin
  u : entity work.asyncreg port map (clk => clk, rst => rst, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "loaded q " & integer'image(q);
    rst <= '1'; wait for 0 fs; report "reset, delta 1 q " & integer'image(q);
    wait for 0 fs; report "reset, delta 2 q " & integer'image(q);
    wait for 1 ns; rst <= '0'; wait for 1 ns; report "released, clock high q " & integer'image(q);
    clk <= '0'; rst <= '1'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge under reset q " & integer'image(q);
    clk <= '0'; wait for 1 ns; clk <= '1'; rst <= '0'; wait for 1 ns; report "released with the edge q " & integer'image(q);
    wait;
  end process;
end;

entity pair is port (clk : in bit; d : in integer; q : out integer := 0; raced : out integer := 0); end;
architecture x of pair is
  signal r1 : integer := 0; signal late : bit := '0';
begin
  process (clk) begin if rising_edge(clk) then r1 <= d; end if; end process;
  process (clk) begin if rising_edge(clk) then q <= r1; end if; end process;
  late <= clk;
  process (late) begin if rising_edge(late) then raced <= r1; end if; end process;
end;

entity lateclock is end;
architecture t of lateclock is
  signal clk : bit := '0'; signal d : integer := 6; signal q : integer := 0; signal raced : integer := 0;
begin
  u : entity work.pair port map (clk => clk, d => d, q => q, raced => raced);
  process begin
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "delta 1 q " & integer'image(q) & " raced " & integer'image(raced);
    wait for 0 fs; report "delta 2 q " & integer'image(q) & " raced " & integer'image(raced);
    wait for 0 fs; report "delta 3 q " & integer'image(q) & " raced " & integer'image(raced);
    wait for 0 fs; report "delta 4 q " & integer'image(q) & " raced " & integer'image(raced);
    wait for 1 ns; clk <= '0'; wait for 1 ns; clk <= '1';
    wait for 1 ns; report "second edge q " & integer'image(q) & " raced " & integer'image(raced);
    wait;
  end process;
end;

entity selfwake is port (a : in integer; y : out integer := 0); end;
architecture x of selfwake is
  signal s : integer := 0;
begin
  process (a, s) begin
    if a'event then s <= s + 1; end if;
    y <= s * 10;
  end process;
end;

entity wakesitself is end;
architecture t of wakesitself is
  signal a : integer := 0; signal y : integer := 0;
begin
  u : entity work.selfwake port map (a => a, y => y);
  process begin
    wait for 1 ns; a <= 1;
    wait for 0 fs; report "delta 1 y " & integer'image(y);
    wait for 0 fs; report "delta 2 y " & integer'image(y);
    wait for 0 fs; report "delta 3 y " & integer'image(y);
    wait for 0 fs; report "delta 4 y " & integer'image(y);
    wait;
  end process;
end;

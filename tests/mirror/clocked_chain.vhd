-- Registers in a chain: shift registers, two registers that swap, a register
-- feeding logic feeding a register, a pipeline of instances, and the race of
-- a register whose clock arrives a delta cycle late.
entity shift is port (clk : in bit; d : in integer; q0 : out integer := 0; q1 : out integer := 0; q2 : out integer := 0); end;
architecture a of shift is
  signal a : integer := 0; signal b : integer := 0; signal c : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then a <= d; b <= a; c <= b; end if; end process;
  q0 <= a; q1 <= b; q2 <= c;
end;

entity shiftback is port (clk : in bit; d : in integer; q0 : out integer := 0; q1 : out integer := 0; q2 : out integer := 0); end;
architecture a of shiftback is
  signal a : integer := 0; signal b : integer := 0; signal c : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then c <= b; b <= a; a <= d; end if; end process;
  q0 <= a; q1 <= b; q2 <= c;
end;

entity shiftarray is port (clk : in bit; d : in integer; first : out integer := 0; last : out integer := 0; sum : out integer := 0); end;
architecture a of shiftarray is
  type ints is array (0 to 3) of integer;
  signal taps : ints := (1, 2, 3, 4);
begin
  process (clk) begin
    if clk'event and clk = '1' then
      for i in 1 to 3 loop taps(i) <= taps(i - 1); end loop;
      taps(0) <= d;
    end if;
  end process;
  first <= taps(0); last <= taps(3); sum <= taps(0) + taps(1) + taps(2) + taps(3);
end;

entity swap is port (clk : in bit; a : out integer := 0; b : out integer := 0); end;
architecture a of swap is
  signal x : integer := 1; signal y : integer := 2;
begin
  process (clk) begin if clk'event and clk = '1' then x <= y; y <= x; end if; end process;
  a <= x; b <= y;
end;

entity swaptwo is port (clk : in bit; a : out integer := 0; b : out integer := 0); end;
architecture a of swaptwo is
  signal x : integer := 1; signal y : integer := 2;
begin
  process (clk) begin if clk'event and clk = '1' then x <= y; end if; end process;
  process (clk) begin if clk'event and clk = '1' then y <= x; end if; end process;
  a <= x; b <= y;
end;

entity between is port (clk : in bit; d : in integer; mid : out integer := 0; q : out integer := 0); end;
architecture a of between is
  signal r1 : integer := 0; signal w : integer := 0; signal r2 : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r1 <= d; end if; end process;
  w <= r1 * 2;
  process (clk) begin if clk'event and clk = '1' then r2 <= w + 1; end if; end process;
  mid <= w; q <= r2;
end;

entity late is port (clk : in bit; d : in integer; q1 : out integer := 0; q2 : out integer := 0); end;
architecture a of late is
  signal clk2 : bit := '0'; signal r1 : integer := 0; signal r2 : integer := 0;
begin
  clk2 <= clk;
  process (clk) begin if clk'event and clk = '1' then r1 <= d; end if; end process;
  process (clk2) begin if clk2'event and clk2 = '1' then r2 <= r1; end if; end process;
  q1 <= r1; q2 <= r2;
end;

entity early is port (clk : in bit; d : in integer; q1 : out integer := 0; q2 : out integer := 0); end;
architecture a of early is
  signal clk2 : bit := '0'; signal r1 : integer := 0; signal r2 : integer := 0;
begin
  clk2 <= clk;
  process (clk2) begin if clk2'event and clk2 = '1' then r1 <= d; end if; end process;
  process (clk) begin if clk'event and clk = '1' then r2 <= r1; end if; end process;
  q1 <= r1; q2 <= r2;
end;

entity even is port (clk : in bit; d : in integer; q1 : out integer := 0; q2 : out integer := 0); end;
architecture a of even is
  signal clk2 : bit := '0'; signal r1 : integer := 0; signal w : integer := 0; signal r2 : integer := 0;
begin
  clk2 <= clk;
  process (clk) begin if clk'event and clk = '1' then r1 <= d; end if; end process;
  w <= r1;
  process (clk2) begin if clk2'event and clk2 = '1' then r2 <= w; end if; end process;
  q1 <= r1; q2 <= r2;
end;

entity stage is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of stage is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= d + 1; end if; end process;
  q <= r;
end;

entity pipe is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of pipe is
  signal s1 : integer := 0; signal s2 : integer := 0;
begin
  a : entity work.stage port map (clk => clk, d => d, q => s1);
  b : entity work.stage port map (clk => clk, d => s1, q => s2);
  c : entity work.stage port map (clk => clk, d => s2, q => q);
end;

entity shiftforward is end;
architecture t of shiftforward is
  signal clk : bit := '0'; signal d : integer := 1;
  signal q0 : integer := 0; signal q1 : integer := 0; signal q2 : integer := 0;
  function img (i : integer) return string is begin return integer'image(i); end;
begin
  u : entity work.shift port map (clk => clk, d => d, q0 => q0, q1 => q1, q2 => q2);
  process begin
    wait for 1 ns; clk <= '1';
    wait for 0 fs; wait for 0 fs; wait for 0 fs; report "two deltas after edge 1: " & img(q0) & " " & img(q1) & " " & img(q2);
    d <= 2; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2: " & img(q0) & " " & img(q1) & " " & img(q2);
    d <= 3; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 3: " & img(q0) & " " & img(q1) & " " & img(q2);
    d <= 4; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 4: " & img(q0) & " " & img(q1) & " " & img(q2);
    wait;
  end process;
end;

entity shiftreversed is end;
architecture t of shiftreversed is
  signal clk : bit := '0'; signal d : integer := 1;
  signal q0 : integer := 0; signal q1 : integer := 0; signal q2 : integer := 0;
  function img (i : integer) return string is begin return integer'image(i); end;
begin
  u : entity work.shiftback port map (clk => clk, d => d, q0 => q0, q1 => q1, q2 => q2);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 1: " & img(q0) & " " & img(q1) & " " & img(q2);
    d <= 2; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2: " & img(q0) & " " & img(q1) & " " & img(q2);
    d <= 3; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 3: " & img(q0) & " " & img(q1) & " " & img(q2);
    wait;
  end process;
end;

entity arrayloop is end;
architecture t of arrayloop is
  signal clk : bit := '0'; signal d : integer := 10;
  signal first : integer := 0; signal last : integer := 0; signal sum : integer := 0;
  function img (i : integer) return string is begin return integer'image(i); end;
begin
  u : entity work.shiftarray port map (clk => clk, d => d, first => first, last => last, sum => sum);
  process begin
    report "at start first " & img(first) & " last " & img(last) & " sum " & img(sum);
    wait for 1 ns; report "after 1ns first " & img(first) & " last " & img(last) & " sum " & img(sum);
    clk <= '1'; wait for 1 ns; report "after edge 1 first " & img(first) & " last " & img(last) & " sum " & img(sum);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 first " & img(first) & " last " & img(last) & " sum " & img(sum);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 3 first " & img(first) & " last " & img(last) & " sum " & img(sum);
    wait;
  end process;
end;

entity swapone is end;
architecture t of swapone is
  signal clk : bit := '0'; signal a : integer := 0; signal b : integer := 0;
  function img (i : integer) return string is begin return integer'image(i); end;
begin
  u : entity work.swap port map (clk => clk, a => a, b => b);
  process begin
    wait for 1 ns; report "before a " & img(a) & " b " & img(b);
    clk <= '1'; wait for 0 fs; wait for 0 fs; report "one delta after the edge a " & img(a) & " b " & img(b);
    wait for 0 fs; report "two deltas after the edge a " & img(a) & " b " & img(b);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 a " & img(a) & " b " & img(b);
    wait;
  end process;
end;

entity swapapart is end;
architecture t of swapapart is
  signal clk : bit := '0'; signal a : integer := 0; signal b : integer := 0;
  function img (i : integer) return string is begin return integer'image(i); end;
begin
  u : entity work.swaptwo port map (clk => clk, a => a, b => b);
  process begin
    wait for 1 ns; report "before a " & img(a) & " b " & img(b);
    clk <= '1'; wait for 1 ns; report "after edge 1 a " & img(a) & " b " & img(b);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 a " & img(a) & " b " & img(b);
    wait;
  end process;
end;

entity logicbetween is end;
architecture t of logicbetween is
  signal clk : bit := '0'; signal d : integer := 5; signal mid : integer := 0; signal q : integer := 0;
  function img (i : integer) return string is begin return integer'image(i); end;
begin
  u : entity work.between port map (clk => clk, d => d, mid => mid, q => q);
  process begin
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "at edge 1 mid " & img(mid) & " q " & img(q);
    wait for 0 fs; report "one delta later mid " & img(mid) & " q " & img(q);
    wait for 0 fs; report "two deltas later mid " & img(mid) & " q " & img(q);
    wait for 0 fs; report "three deltas later mid " & img(mid) & " q " & img(q);
    wait for 0 fs; report "four deltas later mid " & img(mid) & " q " & img(q);
    d <= 7; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 mid " & img(mid) & " q " & img(q);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 3 mid " & img(mid) & " q " & img(q);
    wait;
  end process;
end;

entity lateclock is end;
architecture t of lateclock is
  signal clk : bit := '0'; signal d : integer := 5; signal q1 : integer := 0; signal q2 : integer := 0;
  function img (i : integer) return string is begin return integer'image(i); end;
begin
  u : entity work.late port map (clk => clk, d => d, q1 => q1, q2 => q2);
  process begin
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "at the edge q1 " & img(q1) & " q2 " & img(q2);
    wait for 0 fs; report "one delta later q1 " & img(q1) & " q2 " & img(q2);
    wait for 0 fs; report "two deltas later q1 " & img(q1) & " q2 " & img(q2);
    wait for 0 fs; report "three deltas later q1 " & img(q1) & " q2 " & img(q2);
    d <= 6; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 q1 " & img(q1) & " q2 " & img(q2);
    wait;
  end process;
end;

entity latesource is end;
architecture t of latesource is
  signal clk : bit := '0'; signal d : integer := 5; signal q1 : integer := 0; signal q2 : integer := 0;
  function img (i : integer) return string is begin return integer'image(i); end;
begin
  u : entity work.early port map (clk => clk, d => d, q1 => q1, q2 => q2);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 1 q1 " & img(q1) & " q2 " & img(q2);
    d <= 6; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 q1 " & img(q1) & " q2 " & img(q2);
    wait;
  end process;
end;

entity lateboth is end;
architecture t of lateboth is
  signal clk : bit := '0'; signal d : integer := 5; signal q1 : integer := 0; signal q2 : integer := 0;
  function img (i : integer) return string is begin return integer'image(i); end;
begin
  u : entity work.even port map (clk => clk, d => d, q1 => q1, q2 => q2);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 1 q1 " & img(q1) & " q2 " & img(q2);
    d <= 6; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 q1 " & img(q1) & " q2 " & img(q2);
    wait;
  end process;
end;

entity pipeline is end;
architecture t of pipeline is
  signal clk : bit := '0'; signal d : integer := 10; signal q : integer := 0;
begin
  u : entity work.pipe port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 1 q " & integer'image(q);
    d <= 20; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 q " & integer'image(q);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 3 q " & integer'image(q);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 4 q " & integer'image(q);
    wait;
  end process;
end;

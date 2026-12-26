-- Counters and clock dividers: a counter that wraps, one that counts to a
-- number, up and down, loadable; a register that toggles and clocks another
-- register, a ripple counter, data crossing to a divided clock, a sum kept
-- in a process variable, and an instance's output as the clock of others.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity count3 is port (clk : in bit; n : out unsigned(2 downto 0) := "000"); end;
architecture a of count3 is
  signal r : unsigned(2 downto 0) := "101";
begin
  process (clk) begin if clk'event and clk = '1' then r <= r + 1; end if; end process;
  n <= r;
end;

entity countto is port (clk : in bit; n : out integer := 0; last : out bit := '0'); end;
architecture a of countto is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then if r = 4 then r <= 0; else r <= r + 1; end if; end if; end process;
  n <= r; last <= '1' when r = 4 else '0';
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity updown is port (clk : in bit; up : in bit; n : out unsigned(3 downto 0) := "0000"); end;
architecture a of updown is
  signal r : unsigned(3 downto 0) := "0001";
begin
  process (clk) begin if clk'event and clk = '1' then if up = '1' then r <= r + 1; else r <= r - 1; end if; end if; end process;
  n <= r;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity loadable is port (clk : in bit; load : in bit; en : in bit; d : in unsigned(3 downto 0); n : out unsigned(3 downto 0) := "0000"); end;
architecture a of loadable is
  signal r : unsigned(3 downto 0) := "0000";
begin
  process (clk) begin if clk'event and clk = '1' then if load = '1' then r <= d; elsif en = '1' then r <= r + 1; end if; end if; end process;
  n <= r;
end;

entity divider is port (clk : in bit; half : out bit := '0'; n : out integer := 0); end;
architecture a of divider is
  signal h : bit := '0'; signal c : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then h <= not h; end if; end process;
  process (h) begin if h'event and h = '1' then c <= c + 1; end if; end process;
  half <= h; n <= c;
end;

entity ripple is port (clk : in bit; n : out integer := 0); end;
architecture a of ripple is
  signal b0 : bit := '1'; signal b1 : bit := '1'; signal b2 : bit := '1';
  function v (b : bit; w : integer) return integer is begin if b = '1' then return w; else return 0; end if; end;
begin
  process (clk) begin if clk'event and clk = '1' then b0 <= not b0; end if; end process;
  process (b0) begin if b0'event and b0 = '0' then b1 <= not b1; end if; end process;
  process (b1) begin if b1'event and b1 = '0' then b2 <= not b2; end if; end process;
  n <= v(b2, 4) + v(b1, 2) + v(b0, 1);
end;

entity crossing is port (clk : in bit; d : in integer; q1 : out integer := 0; q2 : out integer := 0); end;
architecture a of crossing is
  signal h : bit := '0'; signal r1 : integer := 0; signal r2 : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then h <= not h; end if; end process;
  process (clk) begin if clk'event and clk = '1' then r1 <= d; end if; end process;
  process (h) begin if h'event and h = '1' then r2 <= r1; end if; end process;
  q1 <= r1; q2 <= r2;
end;

entity enabled is port (clk : in bit; d : in integer; q1 : out integer := 0; q2 : out integer := 0); end;
architecture a of enabled is
  signal h : bit := '0'; signal r1 : integer := 0; signal r2 : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then h <= not h; end if; end process;
  process (clk) begin if clk'event and clk = '1' then r1 <= d; end if; end process;
  process (clk) begin if clk'event and clk = '1' then if h = '0' then r2 <= r1; end if; end if; end process;
  q1 <= r1; q2 <= r2;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity wraps is end;
architecture t of wraps is
  signal clk : bit := '0'; signal n : unsigned(2 downto 0) := "000";
begin
  u : entity work.count3 port map (clk => clk, n => n);
  process begin
    report "at start n " & integer'image(to_integer(n));
    wait for 1 ns; report "after 1ns n " & integer'image(to_integer(n));
    for i in 1 to 4 loop
      clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns;
      report "after edge " & integer'image(i) & " n " & integer'image(to_integer(n));
    end loop;
    wait;
  end process;
end;

entity countsto is end;
architecture t of countsto is
  signal clk : bit := '0'; signal n : integer := 0; signal last : bit := '0';
begin
  u : entity work.countto port map (clk => clk, n => n, last => last);
  process begin
    for i in 1 to 3 loop wait for 1 ns; clk <= '1'; wait for 1 ns; clk <= '0'; end loop;
    report "after edge 3 n " & integer'image(n) & " last " & bit'image(last);
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "at edge 4 n " & integer'image(n) & " last " & bit'image(last);
    wait for 0 fs; report "one delta later n " & integer'image(n) & " last " & bit'image(last);
    wait for 0 fs; report "two deltas later n " & integer'image(n) & " last " & bit'image(last);
    wait for 1 ns; clk <= '0'; wait for 1 ns; clk <= '1';
    wait for 0 fs; wait for 0 fs; wait for 0 fs; report "two deltas after edge 5 n " & integer'image(n) & " last " & bit'image(last);
    wait for 1 ns; report "after edge 5 n " & integer'image(n) & " last " & bit'image(last);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity upanddown is end;
architecture t of upanddown is
  signal clk : bit := '0'; signal up : bit := '0'; signal n : unsigned(3 downto 0) := "0000";
begin
  u : entity work.updown port map (clk => clk, up => up, n => n);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "down n " & integer'image(to_integer(n));
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "down n " & integer'image(to_integer(n));
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "down n " & integer'image(to_integer(n));
    clk <= '0'; up <= '1'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "up n " & integer'image(to_integer(n));
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "up n " & integer'image(to_integer(n));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity loads is end;
architecture t of loads is
  signal clk : bit := '0'; signal load : bit := '1'; signal en : bit := '0';
  signal d : unsigned(3 downto 0) := "1001"; signal n : unsigned(3 downto 0) := "0000";
begin
  u : entity work.loadable port map (clk => clk, load => load, en => en, d => d, n => n);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "load n " & integer'image(to_integer(n));
    clk <= '0'; load <= '0'; en <= '1'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "count n " & integer'image(to_integer(n));
    clk <= '0'; load <= '1'; d <= to_unsigned(14, 4); wait for 1 ns; clk <= '1'; wait for 1 ns; report "load and count n " & integer'image(to_integer(n));
    clk <= '0'; load <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "count n " & integer'image(to_integer(n));
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "count n " & integer'image(to_integer(n));
    clk <= '0'; en <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "neither n " & integer'image(to_integer(n));
    wait;
  end process;
end;

entity divides is end;
architecture t of divides is
  signal clk : bit := '0'; signal half : bit := '0'; signal n : integer := 0;
begin
  u : entity work.divider port map (clk => clk, half => half, n => n);
  process begin
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "at edge 1 half " & bit'image(half) & " n " & integer'image(n);
    wait for 0 fs; report "one delta later half " & bit'image(half) & " n " & integer'image(n);
    wait for 0 fs; report "two deltas later half " & bit'image(half) & " n " & integer'image(n);
    wait for 0 fs; report "three deltas later half " & bit'image(half) & " n " & integer'image(n);
    wait for 1 ns; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 half " & bit'image(half) & " n " & integer'image(n);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 3 half " & bit'image(half) & " n " & integer'image(n);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 4 half " & bit'image(half) & " n " & integer'image(n);
    wait;
  end process;
end;

entity ripples is end;
architecture t of ripples is
  signal clk : bit := '0'; signal n : integer := 0;
begin
  u : entity work.ripple port map (clk => clk, n => n);
  process begin
    report "at start n " & integer'image(n);
    wait for 1 ns; report "after 1ns n " & integer'image(n);
    clk <= '1';
    wait for 0 fs; report "at edge 1 n " & integer'image(n);
    wait for 0 fs; report "one delta later n " & integer'image(n);
    wait for 0 fs; report "two deltas later n " & integer'image(n);
    wait for 0 fs; report "three deltas later n " & integer'image(n);
    wait for 0 fs; report "four deltas later n " & integer'image(n);
    wait for 0 fs; report "five deltas later n " & integer'image(n);
    wait for 1 ns; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 n " & integer'image(n);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 3 n " & integer'image(n);
    wait;
  end process;
end;

entity crosses is end;
architecture t of crosses is
  signal clk : bit := '0'; signal d : integer := 5; signal q1 : integer := 0; signal q2 : integer := 0;
begin
  u : entity work.crossing port map (clk => clk, d => d, q1 => q1, q2 => q2);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 1 q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    d <= 6; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    d <= 7; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 3 q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    wait;
  end process;
end;

entity enabledinstead is end;
architecture t of enabledinstead is
  signal clk : bit := '0'; signal d : integer := 5; signal q1 : integer := 0; signal q2 : integer := 0;
begin
  u : entity work.enabled port map (clk => clk, d => d, q1 => q1, q2 => q2);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 1 q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    d <= 6; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    d <= 7; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 3 q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    wait;
  end process;
end;

entity sum is port (clk : in bit; d : in integer; q : out integer := 0; twice : out integer := 0); end;
architecture a of sum is
begin
  process (clk)
    variable v : integer := 0;
  begin
    if clk'event and clk = '1' then v := v + d; q <= v; v := v + d; twice <= v; v := v - d; end if;
  end process;
end;

entity accumulates is end;
architecture t of accumulates is
  signal clk : bit := '0'; signal d : integer := 5; signal q : integer := 0; signal t : integer := 0;
  signal q2 : integer := 0; signal t2 : integer := 0;
begin
  u : entity work.sum port map (clk => clk, d => d, q => q, twice => t);
  w : entity work.sum port map (clk => clk, d => 1, q => q2, twice => t2);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 1 sum " & integer'image(q) & " twice " & integer'image(t) & " other " & integer'image(q2) & " " & integer'image(t2);
    clk <= '0'; d <= 6; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 2 sum " & integer'image(q) & " twice " & integer'image(t) & " other " & integer'image(q2) & " " & integer'image(t2);
    wait;
  end process;
end;

entity toggle is port (clk : in bit; h : out bit := '0'); end;
architecture a of toggle is
begin
  process (clk) begin if clk'event and clk = '1' then h <= not h; end if; end process;
end;

entity tick is port (clk : in bit; n : out integer := 0); end;
architecture a of tick is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= r + 1; end if; end process;
  n <= r;
end;

entity take is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of take is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= d; end if; end process;
  q <= r;
end;

entity halved is port (clk : in bit; n : out integer := 0; m : out integer := 0); end;
architecture a of halved is
  signal h : bit := '0';
begin
  a : entity work.toggle port map (clk => clk, h => h);
  b : entity work.tick port map (clk => h, n => n);
  c : entity work.take port map (clk => h, d => n, q => m);
end;

entity outputasclock is end;
architecture t of outputasclock is
  signal clk : bit := '0'; signal n : integer := 0; signal m : integer := 0;
begin
  u : entity work.halved port map (clk => clk, n => n, m => m);
  process begin
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "at edge 1 n " & integer'image(n) & " m " & integer'image(m);
    wait for 0 fs; report "one delta later n " & integer'image(n) & " m " & integer'image(m);
    wait for 0 fs; report "two deltas later n " & integer'image(n) & " m " & integer'image(m);
    wait for 0 fs; report "three deltas later n " & integer'image(n) & " m " & integer'image(m);
    wait for 0 fs; report "four deltas later n " & integer'image(n) & " m " & integer'image(m);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns;
    report "after edge 3 n " & integer'image(n) & " m " & integer'image(m);
    wait;
  end process;
end;

-- Hierarchy: an entity inside an entity inside a test, the same entity several
-- times, one instance feeding the next, an output read back by the entity that
-- drives it, inputs and outputs left unconnected (open).
entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;

entity two is port (a : in integer; y : out integer := 0); end;
architecture a of two is
  signal mid : integer := 0;
begin
  s1 : entity work.inc port map (a => a, y => mid);
  s2 : entity work.inc port map (a => mid, y => y);
end;

entity three is port (a : in integer; y : out integer := 0); end;
architecture a of three is
  signal mid : integer := 0;
begin
  s1 : entity work.two port map (a => a, y => mid);
  s2 : entity work.inc port map (a => mid, y => y);
end;

entity count is port (clk : in bit; n : out integer := 0); end;
architecture a of count is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= r + 1; end if; end process;
  n <= r;
end;

entity acc is port (clk : in bit; n : out integer := 0; twice : out integer := 0); end;
architecture a of acc is begin
  process (clk) begin if clk'event and clk = '1' then n <= n + 1; end if; end process;
  twice <= n * 2;
end;

library ieee; use ieee.std_logic_1164.all;
entity opt is port (a : in integer := 0; b : in bit := '0'; c : in std_logic := 'U';
  y : out integer := 0; yb : out bit := '0'; yc : out std_logic := 'U'; spare : out integer := 0); end;
architecture a of opt is begin y <= a + 1; yb <= not b; yc <= c; spare <= a + 100; end;

entity reg is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of reg is begin
  process (clk) begin if clk'event and clk = '1' then q <= d; end if; end process;
end;

entity pipe is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of pipe is
  signal m : integer := 0;
begin
  r1 : entity work.reg port map (clk => clk, d => d, q => m);
  r2 : entity work.reg port map (clk => clk, d => m, q => q);
end;

entity twodeep is end;
architecture t of twodeep is
  signal a : integer := 3; signal y : integer := 0;
begin
  u : entity work.two port map (a => a, y => y);
  process begin
    report "start y " & integer'image(y);
    wait for 0 fs; report "d1 y " & integer'image(y);
    wait for 0 fs; report "d2 y " & integer'image(y);
    wait for 0 fs; report "d3 y " & integer'image(y);
    a <= 10;
    wait for 0 fs; report "w0 y " & integer'image(y);
    wait for 0 fs; report "w1 y " & integer'image(y);
    wait for 0 fs; report "w2 y " & integer'image(y);
    wait for 0 fs; report "w3 y " & integer'image(y);
    wait;
  end process;
end;

entity threedeep is end;
architecture t of threedeep is
  signal a : integer := 3; signal y : integer := 0;
begin
  u : entity work.three port map (a => a, y => y);
  process begin
    report "start y " & integer'image(y);
    wait for 0 fs; report "d1 y " & integer'image(y);
    wait for 0 fs; report "d2 y " & integer'image(y);
    wait for 0 fs; report "d3 y " & integer'image(y);
    wait for 0 fs; report "d4 y " & integer'image(y);
    a <= 10;
    wait for 0 fs; report "w0 y " & integer'image(y);
    wait for 0 fs; report "w1 y " & integer'image(y);
    wait for 0 fs; report "w2 y " & integer'image(y);
    wait for 0 fs; report "w3 y " & integer'image(y);
    wait for 0 fs; report "w4 y " & integer'image(y);
    wait;
  end process;
end;

entity twins is end;
architecture t of twins is
  signal c1 : bit := '0'; signal c2 : bit := '0'; signal n1 : integer := 0; signal n2 : integer := 0;
begin
  u1 : entity work.count port map (clk => c1, n => n1);
  u2 : entity work.count port map (clk => c2, n => n2);
  process begin
    c1 <= '1'; wait for 1 ns; report "one edge on c1: " & integer'image(n1) & " " & integer'image(n2);
    c1 <= '0'; c2 <= '1'; wait for 1 ns; report "one edge on c2: " & integer'image(n1) & " " & integer'image(n2);
    c1 <= '1'; c2 <= '0'; wait for 1 ns; report "second on c1: " & integer'image(n1) & " " & integer'image(n2);
    c1 <= '0'; c2 <= '1'; wait for 0 fs; wait for 0 fs; report "two deltas after c2: " & integer'image(n1) & " " & integer'image(n2);
    wait for 0 fs; report "three deltas after c2: " & integer'image(n1) & " " & integer'image(n2);
    wait;
  end process;
end;

entity feed is end;
architecture t of feed is
  signal a : integer := 0; signal b : integer := 0; signal c : integer := 0; signal d : integer := 0;
begin
  u1 : entity work.inc port map (a => a, y => b);
  u2 : entity work.inc port map (a => b, y => c);
  u3 : entity work.inc port map (a => c, y => d);
  process begin
    report "start " & integer'image(b) & " " & integer'image(c) & " " & integer'image(d);
    wait for 0 fs; report "d1 " & integer'image(b) & " " & integer'image(c) & " " & integer'image(d);
    wait for 0 fs; report "d2 " & integer'image(b) & " " & integer'image(c) & " " & integer'image(d);
    wait for 0 fs; report "d3 " & integer'image(b) & " " & integer'image(c) & " " & integer'image(d);
    a <= 20;
    wait for 0 fs; report "w0 " & integer'image(b) & " " & integer'image(c) & " " & integer'image(d);
    wait for 0 fs; report "w1 " & integer'image(b) & " " & integer'image(c) & " " & integer'image(d);
    wait for 0 fs; report "w2 " & integer'image(b) & " " & integer'image(c) & " " & integer'image(d);
    wait for 0 fs; report "w3 " & integer'image(b) & " " & integer'image(c) & " " & integer'image(d);
    wait;
  end process;
end;

entity readback is end;
architecture t of readback is
  signal clk : bit := '0'; signal n : integer := 0; signal t : integer := 0;
begin
  u : entity work.acc port map (clk => clk, n => n, twice => t);
  process begin
    report "start n " & integer'image(n) & " t " & integer'image(t);
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "d1 n " & integer'image(n) & " t " & integer'image(t);
    wait for 0 fs; report "d2 n " & integer'image(n) & " t " & integer'image(t);
    wait for 0 fs; report "d3 n " & integer'image(n) & " t " & integer'image(t);
    wait for 1 ns; clk <= '0'; wait for 1 ns; clk <= '1';
    wait for 1 ns; report "end n " & integer'image(n) & " t " & integer'image(t);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity openin is end;
architecture t of openin is
  signal y : integer := 0; signal yb : bit := '0'; signal yc : std_logic := 'U';
begin
  u : entity work.opt port map (y => y, yb => yb, yc => yc);
  process begin
    report "start y " & integer'image(y) & " yb " & bit'image(yb) & " yc " & std_logic'image(yc);
    wait for 0 fs; report "d1 y " & integer'image(y) & " yb " & bit'image(yb) & " yc " & std_logic'image(yc);
    wait for 0 fs; report "d2 y " & integer'image(y) & " yb " & bit'image(yb) & " yc " & std_logic'image(yc);
    wait for 1 ns; report "later y " & integer'image(y) & " yb " & bit'image(yb) & " yc " & std_logic'image(yc);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity openout is end;
architecture t of openout is
  signal a : integer := 4; signal b : bit := '1'; signal c : std_logic := '1';
  signal y : integer := 0; signal s : integer := 0;
begin
  u1 : entity work.opt port map (a => a, b => b, c => c, y => y, yb => open, yc => open, spare => open);
  u2 : entity work.opt port map (a => a, b => b, c => c, spare => s);
  process begin
    report "start y " & integer'image(y) & " s " & integer'image(s);
    wait for 0 fs; report "d1 y " & integer'image(y) & " s " & integer'image(s);
    a <= 9;
    wait for 0 fs; report "w0 y " & integer'image(y) & " s " & integer'image(s);
    wait for 0 fs; report "w1 y " & integer'image(y) & " s " & integer'image(s);
    wait;
  end process;
end;

entity later is end;
architecture t of later is
  signal a : integer := 3; signal y : integer := 0;
begin
  u : entity work.opt port map (a => a, y => y);
  process begin
    report "start y " & integer'image(y);
    wait for 0 fs; report "d1 y " & integer'image(y);
    wait for 0 fs; report "d2 y " & integer'image(y);
    a <= 7;
    wait for 0 fs; report "w0 y " & integer'image(y);
    wait for 0 fs; report "w1 y " & integer'image(y);
    wait for 0 fs; report "w2 y " & integer'image(y);
    wait;
  end process;
end;

entity clocked is end;
architecture t of clocked is
  signal clk : bit := '0'; signal d : integer := 5; signal q : integer := 0;
begin
  u : entity work.pipe port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 1 q " & integer'image(q);
    d <= 6; clk <= '0'; wait for 1 ns; clk <= '1';
    wait for 0 fs; report "edge 2, at the edge q " & integer'image(q);
    wait for 0 fs; report "edge 2, a delta later q " & integer'image(q);
    wait for 1 ns; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 3 q " & integer'image(q);
    wait;
  end process;
end;

entity positional is end;
architecture t of positional is
  signal a : integer := 3; signal y : integer := 0;
begin
  u : entity work.inc port map (a, y);
  process begin
    report "start " & integer'image(y);
    wait for 0 fs; report "d1 " & integer'image(y);
    a <= 30;
    wait for 0 fs; report "w1 " & integer'image(y);
    wait for 0 fs; report "w2 " & integer'image(y);
    wait;
  end process;
end;

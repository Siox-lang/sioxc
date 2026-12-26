-- Shapes of a clocked process and paths of a clock: an else branch of the
-- edge test, two edge tests in one process, an edge and a condition in one
-- test, two clocks in one chain, an output port read by its own design, a
-- reset value read from a port; a clock that is an array element, a record
-- field, or handed to an instance as an element or an expression.
package process_types is
  type bus_t is record clk : bit; en : bit; end record;
end;

entity reg is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of reg is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= d; end if; end process;
  q <= r;
end;

entity elsebranch is port (clk : in bit; d : in integer; q : out integer := 0; z : out integer := 0); end;
architecture a of elsebranch is
  signal r : integer := 0; signal c : integer := 0;
begin
  process (clk, d) begin if clk'event and clk = '1' then r <= d; else c <= d + 1; end if; end process;
  q <= r; z <= c;
end;

entity dual is port (clk : in bit; d : in integer; a : out integer := 0; b : out integer := 0); end;
architecture a of dual is
  signal ra : integer := 0; signal rb : integer := 0;
begin
  process (clk) begin
    if clk'event and clk = '1' then ra <= d; end if;
    if clk'event and clk = '0' then rb <= d; end if;
  end process;
  a <= ra; b <= rb;
end;

entity edgeand is port (clk : in bit; en : in bit; d : in integer; q : out integer := 0); end;
architecture a of edgeand is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' and en = '1' then r <= d; end if; end process;
  q <= r;
end;

entity twoclk is port (a : in bit; b : in bit; q : out integer := 0); end;
architecture a of twoclk is
  signal r : integer := 0;
begin
  process (a, b) begin if a'event and a = '1' then r <= r + 1; elsif b'event and b = '1' then r <= r + 10; end if; end process;
  q <= r;
end;

entity readout is port (clk : in bit; q : out integer := 0; y : out integer := 0); end;
architecture a of readout is
begin
  process (clk) begin if clk'event and clk = '1' then q <= q + 1; end if; end process;
  y <= q * 2;
end;

entity resetto is port (clk : in bit; rst : in bit; v : in integer; d : in integer; q : out integer := 0); end;
architecture a of resetto is
  signal r : integer := 0;
begin
  process (clk, rst, v) begin if rst = '1' then r <= v; elsif clk'event and clk = '1' then r <= d; end if; end process;
  q <= r;
end;

entity arrclk is port (clks : in bit_vector(0 to 1); n0 : out integer := 0; n1 : out integer := 0); end;
architecture a of arrclk is
  signal a : integer := 0; signal b : integer := 0;
begin
  process (clks(0)) begin if clks(0)'event and clks(0) = '1' then a <= a + 1; end if; end process;
  process (clks(1)) begin if clks(1)'event and clks(1) = '1' then b <= b + 1; end if; end process;
  n0 <= a; n1 <= b;
end;

use work.process_types.all;
entity structclk is port (b : in bus_t; d : in integer; q : out integer := 0); end;
architecture a of structclk is
  signal r : integer := 0;
begin
  process (b.clk) begin if b.clk'event and b.clk = '1' then if b.en = '1' then r <= d; end if; end if; end process;
  q <= r;
end;

entity elemtop is port (clks : in bit_vector(0 to 1); d : in integer; q1 : out integer := 0; q2 : out integer := 0); end;
architecture a of elemtop is
  signal r1 : integer := 0;
begin
  process (clks(1)) begin if clks(1)'event and clks(1) = '1' then r1 <= d; end if; end process;
  u : entity work.reg port map (clk => clks(1), d => r1, q => q2);
  q1 <= r1;
end;

entity exprtop is port (clk : in bit; d : in integer; q1 : out integer := 0; q2 : out integer := 0); end;
architecture a of exprtop is
  signal r1 : integer := 0;
begin
  process (clk) begin if clk'event and clk = '0' then r1 <= d; end if; end process;
  u : entity work.reg port map (clk => not clk, d => r1, q => q2);
  q1 <= r1;
end;

entity elseofedge is end;
architecture t of elseofedge is
  signal clk : bit := '0'; signal d : integer := 4; signal q : integer := 0; signal z : integer := 0;
begin
  u : entity work.elsebranch port map (clk => clk, d => d, q => q, z => z);
  process begin
    report "at start q " & integer'image(q) & " z " & integer'image(z);
    wait for 0 fs; report "one delta in q " & integer'image(q) & " z " & integer'image(z);
    wait for 0 fs; report "two deltas in q " & integer'image(q) & " z " & integer'image(z);
    wait for 1 ns; d <= 6; wait for 1 ns; report "data changes q " & integer'image(q) & " z " & integer'image(z);
    d <= 8; clk <= '1'; wait for 1 ns; report "rise with data q " & integer'image(q) & " z " & integer'image(z);
    d <= 9; wait for 1 ns; report "data, clock high q " & integer'image(q) & " z " & integer'image(z);
    d <= 10; clk <= '0'; wait for 1 ns; report "fall with data q " & integer'image(q) & " z " & integer'image(z);
    wait;
  end process;
end;

entity bothinone is end;
architecture t of bothinone is
  signal clk : bit := '1'; signal d : integer := 1; signal a : integer := 0; signal b : integer := 0;
begin
  u : entity work.dual port map (clk => clk, d => d, a => a, b => b);
  process begin
    wait for 1 ns; report "at first a " & integer'image(a) & " b " & integer'image(b);
    clk <= '0'; wait for 1 ns; report "fall a " & integer'image(a) & " b " & integer'image(b);
    d <= 2; clk <= '1'; wait for 1 ns; report "rise a " & integer'image(a) & " b " & integer'image(b);
    d <= 3; clk <= '0'; wait for 1 ns; report "fall a " & integer'image(a) & " b " & integer'image(b);
    wait;
  end process;
end;

entity edgeandlevel is end;
architecture t of edgeandlevel is
  signal clk : bit := '0'; signal en : bit := '0'; signal d : integer := 5; signal q : integer := 0;
begin
  u : entity work.edgeand port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "not enabled q " & integer'image(q);
    en <= '1'; wait for 1 ns; report "enable rises, clock high q " & integer'image(q);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "enabled q " & integer'image(q);
    wait;
  end process;
end;

entity twoclockchain is end;
architecture t of twoclockchain is
  signal a : bit := '0'; signal b : bit := '0'; signal q : integer := 0;
begin
  u : entity work.twoclk port map (a => a, b => b, q => q);
  process begin
    wait for 1 ns; a <= '1'; wait for 1 ns; report "a rises q " & integer'image(q);
    b <= '1'; wait for 1 ns; report "b rises q " & integer'image(q);
    a <= '0'; b <= '0'; wait for 1 ns; report "both fall q " & integer'image(q);
    a <= '1'; b <= '1'; wait for 1 ns; report "both rise q " & integer'image(q);
    a <= '0'; wait for 1 ns; a <= '1'; b <= '0'; wait for 1 ns; report "a rises, b falls q " & integer'image(q);
    wait;
  end process;
end;

entity ownoutput is end;
architecture t of ownoutput is
  signal clk : bit := '0'; signal q : integer := 0; signal y : integer := 0;
begin
  u : entity work.readout port map (clk => clk, q => q, y => y);
  process begin
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "at the edge q " & integer'image(q) & " y " & integer'image(y);
    wait for 0 fs; report "one delta later q " & integer'image(q) & " y " & integer'image(y);
    wait for 0 fs; report "two deltas later q " & integer'image(q) & " y " & integer'image(y);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 q " & integer'image(q) & " y " & integer'image(y);
    wait;
  end process;
end;

entity resetvalue is end;
architecture t of resetvalue is
  signal clk : bit := '0'; signal rst : bit := '1'; signal v : integer := 3; signal d : integer := 5; signal q : integer := 0;
begin
  u : entity work.resetto port map (clk => clk, rst => rst, v => v, d => d, q => q);
  process begin
    wait for 1 ns; report "under reset q " & integer'image(q);
    v <= 4; wait for 1 ns; report "value changes under reset q " & integer'image(q);
    rst <= '0'; v <= 8; wait for 1 ns; report "released with a new value q " & integer'image(q);
    v <= 9; wait for 1 ns; report "value changes, no reset q " & integer'image(q);
    clk <= '1'; wait for 1 ns; report "edge q " & integer'image(q);
    wait;
  end process;
end;

entity arrayclock is end;
architecture t of arrayclock is
  signal clks : bit_vector(0 to 1) := "00"; signal n0 : integer := 0; signal n1 : integer := 0;
begin
  u : entity work.arrclk port map (clks => clks, n0 => n0, n1 => n1);
  process begin
    wait for 1 ns; clks(0) <= '1'; wait for 1 ns; report "first rises: " & integer'image(n0) & " " & integer'image(n1);
    clks(1) <= '1'; wait for 1 ns; report "second rises: " & integer'image(n0) & " " & integer'image(n1);
    clks(0) <= '0'; wait for 1 ns; report "first falls: " & integer'image(n0) & " " & integer'image(n1);
    clks(0) <= '1'; clks(1) <= '0'; wait for 1 ns; report "first rises, second falls: " & integer'image(n0) & " " & integer'image(n1);
    clks <= "01"; wait for 1 ns; report "written whole: " & integer'image(n0) & " " & integer'image(n1);
    clks <= "11"; wait for 1 ns; report "written whole, second kept: " & integer'image(n0) & " " & integer'image(n1);
    wait;
  end process;
end;

use work.process_types.all;
entity structclock is end;
architecture t of structclock is
  signal b : bus_t := (clk => '0', en => '0'); signal d : integer := 5; signal q : integer := 0;
begin
  u : entity work.structclk port map (b => b, d => d, q => q);
  process begin
    wait for 1 ns; b.clk <= '1'; wait for 1 ns; report "not enabled q " & integer'image(q);
    b.en <= '1'; wait for 1 ns; report "enable changes, clock high q " & integer'image(q);
    b.clk <= '0'; wait for 1 ns; b.clk <= '1'; wait for 1 ns; report "enabled q " & integer'image(q);
    d <= 6; b.en <= '0'; wait for 1 ns; b.en <= '1'; wait for 1 ns; report "enable pulses q " & integer'image(q);
    wait;
  end process;
end;

entity elementport is end;
architecture t of elementport is
  signal clks : bit_vector(0 to 1) := "00"; signal d : integer := 5; signal q1 : integer := 0; signal q2 : integer := 0;
begin
  u : entity work.elemtop port map (clks => clks, d => d, q1 => q1, q2 => q2);
  process begin
    wait for 1 ns; clks(1) <= '1'; wait for 1 ns; report "after edge 1 q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    clks(1) <= '0'; d <= 6; wait for 1 ns; clks(1) <= '1'; wait for 1 ns; report "after edge 2 q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    wait;
  end process;
end;

entity expressionport is end;
architecture t of expressionport is
  signal clk : bit := '1'; signal d : integer := 5; signal q1 : integer := 0; signal q2 : integer := 0;
begin
  u : entity work.exprtop port map (clk => clk, d => d, q1 => q1, q2 => q2);
  process begin
    wait for 1 ns; clk <= '0'; wait for 1 ns; report "after fall 1 q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    clk <= '1'; d <= 6; wait for 1 ns; clk <= '0'; wait for 1 ns; report "after fall 2 q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    wait;
  end process;
end;

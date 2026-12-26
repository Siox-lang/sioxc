-- What several entities share: constants, functions and types of a package;
-- a constant of an architecture. A call is part of the expression: no delta cycle.
package structure_shared_base is
  constant STEP : integer := 5;
  constant LIMIT : integer := STEP * 4;
  type int4 is array (0 to 3) of integer;
  constant TABLE : int4 := (10, 20, 40, 80);
  constant STAGES : integer := 2;
  type mode is (hold, up, down);
  type pt is record x : integer; y : integer; end record;
  function clamp (v : integer) return integer;
  function mix (a : integer; b : integer) return integer;
  function fact (n : integer) return integer;
  function dist (p : pt) return integer;
  function nxt (m : mode; v : integer) return integer;
end;
package body structure_shared_base is
  function clamp (v : integer) return integer is begin
    if v > LIMIT then return LIMIT; end if;
    return v;
  end;
  function mix (a : integer; b : integer) return integer is
    variable t : integer; variable u : integer;
  begin
    t := a * 2;
    u := t + b;
    return clamp(u);
  end;
  function fact (n : integer) return integer is begin
    if n <= 1 then return 1; end if;
    return n * fact(n - 1);
  end;
  function dist (p : pt) return integer is begin return p.x * p.x + p.y * p.y; end;
  function nxt (m : mode; v : integer) return integer is begin
    case m is
      when hold => return v;
      when up => return clamp(v + STEP);
      when down => return v - STEP;
    end case;
  end;
end;

use work.structure_shared_base.all;
package structure_shared_pkg is
  constant FROM_CALL : integer := clamp(STEP * 100);
end;

use work.structure_shared_base.all;
entity up is port (a : in integer; y : out integer := 0); end;
architecture a of up is begin y <= clamp(a + STEP); end;

use work.structure_shared_base.all;
entity dn is port (a : in integer; y : out integer := 0); end;
architecture a of dn is begin y <= clamp(a - STEP); end;

use work.structure_shared_base.all;
entity mixer is port (clk : in bit; a : in integer; b : in integer; q : out integer := 0); end;
architecture a of mixer is begin
  process (clk) begin if clk'event and clk = '1' then q <= mix(a, b); end if; end process;
end;

use work.structure_shared_base.all;
entity rom is port (i : in integer range 0 to 3; y : out integer := 0); end;
architecture a of rom is begin y <= TABLE(i); end;

use work.structure_shared_base.all;
entity romsum is port (y : out integer := 0); end;
architecture a of romsum is begin y <= TABLE(0) + TABLE(1) + TABLE(2) + TABLE(3); end;

use work.structure_shared_base.all;
entity stepper is port (clk : in bit; m : in mode; n : out integer := 0); end;
architecture a of stepper is begin
  process (clk) begin if clk'event and clk = '1' then n <= nxt(m, n); end if; end process;
end;

use work.structure_shared_base.all;
entity far is port (p : in pt; y : out integer := 0); end;
architecture a of far is begin y <= dist(p); end;

use work.structure_shared_base.all;
entity local is port (a : in integer; y : out integer := 0); end;
architecture a of local is
  constant STEP : integer := 1000;
begin
  y <= a + STEP;
end;

entity row is generic (N : integer); port (a : in integer; y : out integer := 0); end;
architecture a of row is
  signal w : integer_vector(0 to N) := (others => 0);
begin
  w(0) <= a;
  g : for i in 0 to N - 1 generate s : entity work.up port map (a => w(i), y => w(i + 1)); end generate;
  y <= w(N);
end;

use work.structure_shared_base.all; use work.structure_shared_pkg.all;
entity sharedbytwo is end;
architecture t of sharedbytwo is
  signal a : integer := 3; signal u : integer := 0; signal d : integer := 0;
begin
  e1 : entity work.up port map (a => a, y => u);
  e2 : entity work.dn port map (a => a, y => d);
  process begin
    report "constants " & integer'image(STEP) & " " & integer'image(LIMIT) & " " & integer'image(FROM_CALL);
    report "in the test " & integer'image(clamp(a)) & " " & integer'image(clamp(a * 10));
    wait for 0 fs; report "d1 " & integer'image(u) & " " & integer'image(d);
    a <= 17;
    wait for 0 fs; report "w1 " & integer'image(u) & " " & integer'image(d);
    wait for 0 fs; report "w2 " & integer'image(u) & " " & integer'image(d);
    a <= 40;
    wait for 0 fs; wait for 0 fs; report "clamped " & integer'image(u) & " " & integer'image(d);
    wait;
  end process;
end;

entity calledattheedge is end;
architecture t of calledattheedge is
  signal clk : bit := '0'; signal a : integer := 2; signal b : integer := 3; signal q : integer := 0;
begin
  e : entity work.mixer port map (clk => clk, a => a, b => b, q => q);
  process begin
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "d1 " & integer'image(q);
    wait for 0 fs; report "d2 " & integer'image(q);
    a <= 50; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 2 " & integer'image(q);
    wait;
  end process;
end;

use work.structure_shared_base.all;
entity recursive is end;
architecture t of recursive is
  constant F5 : integer := fact(5);
  signal n : integer := 4; signal y : integer := 0;
begin
  y <= fact(n);
  process begin
    report "fact " & integer'image(fact(1)) & " " & integer'image(fact(n)) & " " & integer'image(F5);
    wait for 0 fs; report "d1 " & integer'image(y);
    n <= 6; report "written, still " & integer'image(fact(n)) & " " & integer'image(y);
    wait for 0 fs; report "w1 " & integer'image(fact(n)) & " " & integer'image(y);
    wait for 0 fs; report "w2 " & integer'image(fact(n)) & " " & integer'image(y);
    wait;
  end process;
end;

use work.structure_shared_base.all;
entity lookup is end;
architecture t of lookup is
  signal i : integer range 0 to 3 := 1; signal y : integer := 0; signal sum : integer := 0;
begin
  e1 : entity work.rom port map (i => i, y => y);
  e2 : entity work.romsum port map (y => sum);
  process begin
    report "in the test " & integer'image(TABLE(0)) & " " & integer'image(TABLE(3));
    wait for 0 fs; report "d1 " & integer'image(y) & " " & integer'image(sum);
    i <= 3;
    wait for 0 fs; report "w1 " & integer'image(y);
    wait for 0 fs; report "w2 " & integer'image(y);
    wait;
  end process;
end;

use work.structure_shared_base.all;
entity sharedenum is end;
architecture t of sharedenum is
  signal clk : bit := '0'; signal m : mode := up; signal n : integer := 0;
begin
  e : entity work.stepper port map (clk => clk, m => m, n => n);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "up " & integer'image(n);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "up " & integer'image(n);
    clk <= '0'; m <= hold; wait for 1 ns; clk <= '1'; wait for 1 ns; report "hold " & integer'image(n);
    clk <= '0'; m <= down; wait for 1 ns; clk <= '1'; m <= up; wait for 1 ns; report "down, and up at the edge " & integer'image(n);
    wait;
  end process;
end;

use work.structure_shared_base.all;
entity sharedrecord is end;
architecture t of sharedrecord is
  signal p : pt := (x => 3, y => 4); signal y : integer := 0;
begin
  e : entity work.far port map (p => p, y => y);
  process begin
    report "in the test " & integer'image(dist(p));
    wait for 0 fs; report "d1 " & integer'image(y);
    p.x <= 0; report "written " & integer'image(dist(p)) & " " & integer'image(y);
    wait for 0 fs; report "w1 " & integer'image(dist(p)) & " " & integer'image(y);
    wait for 0 fs; report "w2 " & integer'image(dist(p)) & " " & integer'image(y);
    wait;
  end process;
end;

use work.structure_shared_base.all;
entity hidden is end;
architecture t of hidden is
  signal a : integer := 1; signal y1 : integer := 0; signal y2 : integer := 0;
begin
  e1 : entity work.local port map (a => a, y => y1);
  e2 : entity work.up port map (a => a, y => y2);
  process begin
    wait for 1 ns; report "inside " & integer'image(y1) & " outside " & integer'image(y2) & " here " & integer'image(STEP);
    wait;
  end process;
end;

use work.structure_shared_base.all;
entity constparam is end;
architecture t of constparam is
  signal a : integer := 1; signal y : integer := 0; signal z : integer := 0;
begin
  e1 : entity work.row generic map (N => STAGES) port map (a => a, y => y);
  e2 : entity work.row generic map (N => STAGES + 1) port map (a => a, y => z);
  process begin
    wait for 1 ns; report "settled " & integer'image(y) & " " & integer'image(z);
    a <= 2;
    wait for 0 fs; wait for 0 fs; wait for 0 fs; wait for 0 fs; report "w4 " & integer'image(y) & " " & integer'image(z);
    wait for 0 fs; report "w5 " & integer'image(y) & " " & integer'image(z);
    wait;
  end process;
end;

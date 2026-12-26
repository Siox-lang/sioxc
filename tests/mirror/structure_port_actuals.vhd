-- What a port is connected to, on the way in: a signal, an expression, a call,
-- a constant (VHDL-2008 allows an expression as the actual of an in port).
package structure_port_actuals_pkg is
  function twice (v : integer) return integer;
  function sum (v : integer; w : integer) return integer;
  constant K : integer := 41;
end;
package body structure_port_actuals_pkg is
  function twice (v : integer) return integer is begin return v * 2; end;
  function sum (v : integer; w : integer) return integer is begin return v + w; end;
end;

entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;

entity buf is port (a : in bit; y : out bit := '0'); end;
architecture a of buf is begin y <= a; end;

entity reg is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of reg is begin
  process (clk) begin if clk'event and clk = '1' then q <= d; end if; end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity neg is port (a : in signed(7 downto 0); y : out integer := 0); end;
architecture a of neg is begin y <= to_integer(a); end;

entity wrap is port (p : in integer; y : out integer := 0); end;
architecture a of wrap is begin
  u : entity work.inc port map (a => p * 2, y => y);
end;

entity byname is end;
architecture t of byname is
  signal x : integer := 3; signal y : integer := 0;
begin
  u : entity work.inc port map (a => x, y => y);
  process begin
    wait for 1 ns; x <= 10; report "written y " & integer'image(y);
    wait for 0 fs; report "w1 y " & integer'image(y);
    wait for 0 fs; report "w2 y " & integer'image(y);
    wait for 0 fs; report "w3 y " & integer'image(y);
    wait;
  end process;
end;

entity byexpr is end;
architecture t of byexpr is
  signal x : integer := 3; signal y : integer := 0;
begin
  u : entity work.inc port map (a => x + 1, y => y);
  process begin
    wait for 1 ns; x <= 10; report "written y " & integer'image(y);
    wait for 0 fs; report "w1 y " & integer'image(y);
    wait for 0 fs; report "w2 y " & integer'image(y);
    wait for 0 fs; report "w3 y " & integer'image(y);
    wait for 0 fs; report "w4 y " & integer'image(y);
    wait;
  end process;
end;

entity exprstart is end;
architecture t of exprstart is
  signal x : bit := '1'; signal z : bit := '1'; signal direct : bit := '0'; signal through : bit := '0';
begin
  u1 : entity work.buf port map (a => x, y => direct);
  u2 : entity work.buf port map (a => x and z, y => through);
  process begin
    report "start " & bit'image(direct) & " " & bit'image(through);
    wait for 0 fs; report "d1 " & bit'image(direct) & " " & bit'image(through);
    wait for 0 fs; report "d2 " & bit'image(direct) & " " & bit'image(through);
    wait for 0 fs; report "d3 " & bit'image(direct) & " " & bit'image(through);
    wait;
  end process;
end;

use work.structure_port_actuals_pkg.all;
entity bycall is end;
architecture t of bycall is
  signal x : integer := 3; signal y : integer := 0;
begin
  u : entity work.inc port map (a => twice(x), y => y);
  process begin
    report "start y " & integer'image(y);
    wait for 0 fs; report "d1 y " & integer'image(y);
    wait for 1 ns; x <= 10; report "written y " & integer'image(y);
    wait for 0 fs; report "w1 y " & integer'image(y);
    wait for 0 fs; report "w2 y " & integer'image(y);
    wait for 0 fs; report "w3 y " & integer'image(y);
    wait;
  end process;
end;

use work.structure_port_actuals_pkg.all;
entity twoargs is end;
architecture t of twoargs is
  signal x : integer := 3; signal z : integer := 100; signal y : integer := 0;
begin
  u : entity work.inc port map (a => sum(x, z), y => y);
  process begin
    wait for 1 ns; x <= 10; report "written y " & integer'image(y);
    wait for 0 fs; report "w1 y " & integer'image(y);
    wait for 0 fs; report "w2 y " & integer'image(y);
    wait for 0 fs; report "w3 y " & integer'image(y);
    z <= 200;
    wait for 0 fs; wait for 0 fs; report "z, two deltas y " & integer'image(y);
    wait for 0 fs; report "z, three deltas y " & integer'image(y);
    wait;
  end process;
end;

use work.structure_port_actuals_pkg.all;
entity fixed is end;
architecture t of fixed is
  signal y1 : integer := 0; signal y2 : integer := 0;
begin
  u1 : entity work.inc port map (a => K, y => y1);
  u2 : entity work.inc port map (a => 5, y => y2);
  process begin
    report "start " & integer'image(y1) & " " & integer'image(y2);
    wait for 0 fs; report "d1 " & integer'image(y1) & " " & integer'image(y2);
    wait for 0 fs; report "d2 " & integer'image(y1) & " " & integer'image(y2);
    wait for 1 ns; report "later " & integer'image(y1) & " " & integer'image(y2);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity converted is end;
architecture t of converted is
  signal x : unsigned(7 downto 0) := to_unsigned(3, 8); signal y : integer := 0;
begin
  u : entity work.neg port map (a => signed(x), y => y);
  process begin
    report "start y " & integer'image(y);
    wait for 0 fs; report "d1 y " & integer'image(y);
    wait for 1 ns; x <= to_unsigned(250, 8); report "written y " & integer'image(y);
    wait for 0 fs; report "w1 y " & integer'image(y);
    wait for 0 fs; report "w2 y " & integer'image(y);
    wait for 0 fs; report "w3 y " & integer'image(y);
    wait;
  end process;
end;

entity lateclock is end;
architecture t of lateclock is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : integer := 7;
  signal m1 : integer := 0; signal q1 : integer := 0; signal m2 : integer := 0; signal q2 : integer := 0;
begin
  a1 : entity work.reg port map (clk => clk, d => d, q => m1);
  a2 : entity work.reg port map (clk => clk, d => m1, q => q1);
  b1 : entity work.reg port map (clk => clk, d => d, q => m2);
  b2 : entity work.reg port map (clk => clk and en, d => m2, q => q2);
  process begin
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "d1 " & integer'image(m1) & " " & integer'image(q1) & " " & integer'image(m2) & " " & integer'image(q2);
    wait for 0 fs; report "d2 " & integer'image(m1) & " " & integer'image(q1) & " " & integer'image(m2) & " " & integer'image(q2);
    wait for 0 fs; report "d3 " & integer'image(m1) & " " & integer'image(q1) & " " & integer'image(m2) & " " & integer'image(q2);
    wait for 1 ns; report "after the edge " & integer'image(m1) & " " & integer'image(q1) & " " & integer'image(m2) & " " & integer'image(q2);
    wait;
  end process;
end;

entity inner is end;
architecture t of inner is
  signal x : integer := 3; signal y : integer := 0;
begin
  u : entity work.wrap port map (p => x, y => y);
  process begin
    wait for 1 ns; x <= 10; report "written y " & integer'image(y);
    wait for 0 fs; report "w1 y " & integer'image(y);
    wait for 0 fs; report "w2 y " & integer'image(y);
    wait for 0 fs; report "w3 y " & integer'image(y);
    wait for 0 fs; report "w4 y " & integer'image(y);
    wait;
  end process;
end;

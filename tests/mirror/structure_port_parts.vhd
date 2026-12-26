-- A port connected to a part of a signal: an element or a slice of a vector, an
-- element of an array, a field of a record, in both directions; and a whole
-- array or record.
package structure_port_parts_pkg is
  type pair is record lo : integer; hi : integer; end record;
  type int3 is array (0 to 2) of integer;
  subtype small is integer range 0 to 1000;
  type small3 is array (0 to 2) of small;
  type pairs is array (0 to 1) of pair;
end;

entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;

entity buf is port (a : in bit; y : out bit := '0'); end;
architecture a of buf is begin y <= a; end;

entity pickbit is port (v : in bit_vector(0 to 3); y : out bit := '0'); end;
architecture a of pickbit is begin
  u : entity work.buf port map (a => v(2), y => y);
end;

entity putbit is port (a : in bit; v : out bit_vector(0 to 3) := "0000"); end;
architecture a of putbit is begin
  u : entity work.buf port map (a => a, y => v(2));
  v(0) <= not a;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity nib is port (a : in unsigned(3 downto 0); y : out unsigned(3 downto 0)); end;
architecture a of nib is begin y <= a + 1; end;

use work.structure_port_parts_pkg.all;
entity swap is port (p : in pair; q : out pair := (0, 0)); end;
architecture a of swap is begin q.lo <= p.hi; q.hi <= p.lo; end;

use work.structure_port_parts_pkg.all;
entity sum3 is port (xs : in small3; y : out integer := 0); end;
architecture a of sum3 is begin y <= xs(0) + xs(1) + xs(2); end;

entity add3 is port (xs : in integer_vector(0 to 2); y : out integer := 0); end;
architecture a of add3 is begin y <= xs(0) + xs(1) + xs(2); end;

entity elemin is end;
architecture t of elemin is
  signal v : bit_vector(0 to 3) := "0000"; signal y : bit := '0';
begin
  u : entity work.pickbit port map (v => v, y => y);
  process begin
    wait for 1 ns; v(1) <= '1';
    wait for 0 fs; wait for 0 fs; report "another element: y " & bit'image(y);
    v(2) <= '1'; report "written y " & bit'image(y);
    wait for 0 fs; report "w1 y " & bit'image(y);
    wait for 0 fs; report "w2 y " & bit'image(y);
    wait;
  end process;
end;

entity elemout is end;
architecture t of elemout is
  signal a : bit := '0'; signal v : bit_vector(0 to 3) := "0000";
begin
  u : entity work.putbit port map (a => a, v => v);
  process begin
    report "start " & bit'image(v(0)) & " " & bit'image(v(1)) & " " & bit'image(v(2)) & " " & bit'image(v(3));
    wait for 0 fs; report "d1 " & bit'image(v(0)) & " " & bit'image(v(1)) & " " & bit'image(v(2)) & " " & bit'image(v(3));
    wait for 1 ns; a <= '1';
    wait for 0 fs; report "w1 " & bit'image(v(0)) & " " & bit'image(v(1)) & " " & bit'image(v(2)) & " " & bit'image(v(3));
    wait for 0 fs; report "w2 " & bit'image(v(0)) & " " & bit'image(v(1)) & " " & bit'image(v(2)) & " " & bit'image(v(3));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity slices is end;
architecture t of slices is
  signal w : unsigned(7 downto 0) := x"03";
begin
  u : entity work.nib port map (a => w(3 downto 0), y => w(7 downto 4));
  process begin
    wait for 1 ns; report "settled " & integer'image(to_integer(w));
    w(3 downto 0) <= to_unsigned(9, 4); report "written " & integer'image(to_integer(w));
    wait for 0 fs; report "w1 " & integer'image(to_integer(w));
    wait for 0 fs; report "w2 " & integer'image(to_integer(w));
    wait for 0 fs; report "w3 " & integer'image(to_integer(w));
    wait;
  end process;
end;

use work.structure_port_parts_pkg.all;
entity arrayelems is end;
architecture t of arrayelems is
  signal xs : int3 := (5, 0, 0);
begin
  u1 : entity work.inc port map (a => xs(0), y => xs(1));
  u2 : entity work.inc port map (a => xs(1), y => xs(2));
  process begin
    report "start " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    wait for 0 fs; report "d1 " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    wait for 0 fs; report "d2 " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    xs(0) <= 50;
    wait for 0 fs; report "w1 " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    wait for 0 fs; report "w2 " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    wait for 0 fs; report "w3 " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    wait;
  end process;
end;

use work.structure_port_parts_pkg.all;
entity fields is end;
architecture t of fields is
  signal s : pair := (lo => 5, hi => 0);
begin
  u : entity work.inc port map (a => s.lo, y => s.hi);
  process begin
    report "start " & integer'image(s.lo) & " " & integer'image(s.hi);
    wait for 0 fs; report "d1 " & integer'image(s.lo) & " " & integer'image(s.hi);
    s.lo <= 50; report "written " & integer'image(s.lo) & " " & integer'image(s.hi);
    wait for 0 fs; report "w1 " & integer'image(s.lo) & " " & integer'image(s.hi);
    wait for 0 fs; report "w2 " & integer'image(s.lo) & " " & integer'image(s.hi);
    wait;
  end process;
end;

use work.structure_port_parts_pkg.all;
entity wholerecord is end;
architecture t of wholerecord is
  signal p : pair := (lo => 1, hi => 2); signal q : pair := (lo => 0, hi => 0);
begin
  u : entity work.swap port map (p => p, q => q);
  process begin
    report "start " & integer'image(q.lo) & " " & integer'image(q.hi);
    wait for 0 fs; report "d1 " & integer'image(q.lo) & " " & integer'image(q.hi);
    p.lo <= 9; report "written " & integer'image(q.lo) & " " & integer'image(q.hi);
    wait for 0 fs; report "w1 " & integer'image(q.lo) & " " & integer'image(q.hi);
    wait for 0 fs; report "w2 " & integer'image(q.lo) & " " & integer'image(q.hi);
    wait;
  end process;
end;

use work.structure_port_parts_pkg.all;
entity wholearray is end;
architecture t of wholearray is
  signal xs : small3 := (1, 2, 3); signal y : integer := 0;
begin
  u : entity work.sum3 port map (xs => xs, y => y);
  process begin
    report "start " & integer'image(y);
    wait for 0 fs; report "d1 " & integer'image(y);
    xs(1) <= 20; report "written " & integer'image(y);
    wait for 0 fs; report "w1 " & integer'image(y);
    wait for 0 fs; report "w2 " & integer'image(y);
    xs(0) <= 10; xs(2) <= 30;
    wait for 0 fs; wait for 0 fs; report "two more written " & integer'image(y);
    wait;
  end process;
end;

use work.structure_port_parts_pkg.all;
entity gathered is end;
architecture t of gathered is
  signal a : small := 1; signal b : small := 2; signal y : integer := 0;
begin
  u : entity work.sum3 port map (xs => (a, b, a + b), y => y);
  process begin
    wait for 1 ns; report "settled " & integer'image(y);
    a <= 10; report "written " & integer'image(y);
    wait for 0 fs; report "w1 " & integer'image(y);
    wait for 0 fs; report "w2 " & integer'image(y);
    wait for 0 fs; report "w3 " & integer'image(y);
    wait;
  end process;
end;

entity sliceofarray is end;
architecture t of sliceofarray is
  signal big : integer_vector(0 to 4) := (1, 2, 3, 4, 5); signal y : integer := 0;
begin
  u : entity work.add3 port map (xs => big(1 to 3), y => y);
  process begin
    report "start " & integer'image(y);
    wait for 0 fs; report "d1 " & integer'image(y);
    big(0) <= 100; big(2) <= 30;
    wait for 0 fs; report "w1 " & integer'image(y);
    wait for 0 fs; report "w2 " & integer'image(y);
    wait;
  end process;
end;

use work.structure_port_parts_pkg.all;
entity fieldofelement is end;
architecture t of fieldofelement is
  signal ps : pairs := ((lo => 1, hi => 2), (lo => 3, hi => 4)); signal y : integer := 0;
begin
  u : entity work.inc port map (a => ps(1).lo, y => y);
  process begin
    report "start " & integer'image(y);
    wait for 0 fs; report "d1 " & integer'image(y);
    ps(1).lo <= 30; ps(0).lo <= 10;
    wait for 0 fs; report "w1 " & integer'image(y);
    wait for 0 fs; report "w2 " & integer'image(y);
    wait;
  end process;
end;

-- The twins of types_index.siox.
package types_index_p is
  type int4 is array (0 to 3) of integer;
  type down4 is array (3 downto 0) of integer;
  function img (a : int4) return string;
end package;
package body types_index_p is
  function img (a : int4) return string is begin
    return integer'image(a(0)) & " " & integer'image(a(1)) & " " & integer'image(a(2)) & " " & integer'image(a(3));
  end;
end package body;

use work.types_index_p.all;
entity pick is port (a : in int4; k : in integer; y : out integer := 0); end;
architecture a of pick is begin y <= a(k); end;

use work.types_index_p.all;
entity rangedown is end;
architecture t of rangedown is
  signal d : down4 := (10, 20, 30, 40);
  function img (d : down4) return string is begin
    return integer'image(d(3)) & " " & integer'image(d(2)) & " " & integer'image(d(1)) & " " & integer'image(d(0));
  end;
begin
  reader : process begin wait on d; wait for 1 ns; report "reader " & img(d); wait; end process;
  process
    variable n : integer := 0;
  begin
    report "d3 " & integer'image(d(3)) & " d2 " & integer'image(d(2)) & " d1 " & integer'image(d(1)) & " d0 " & integer'image(d(0));
    report "left " & integer'image(d'left) & " right " & integer'image(d'right) & " low " & integer'image(d'low) & " high " & integer'image(d'high);
    report "length " & integer'image(d'length) & " ascending " & boolean'image(d'ascending);
    for i in d'range loop n := n * 100 + d(i); end loop;
    report "left to right " & integer'image(n);
    d(3) <= 11; d(0) <= 41;
    wait for 0 fs; report "written " & img(d);
    d <= (1, 2, 3, 4);
    wait for 0 fs; report "aggregate d3 " & integer'image(d(3)) & " d0 " & integer'image(d(0));
    wait;
  end process;
end;

use work.types_index_p.all;
entity rangeoffset is end;
architecture t of rangeoffset is
  type up25 is array (2 to 5) of integer;
begin
  process
    variable e : up25 := (10, 20, 30, 40);
    variable d : down4 := (0, 0, 0, 0);
    variable a : int4 := (0, 0, 0, 0);
  begin
    report "e2 " & integer'image(e(2)) & " e3 " & integer'image(e(3)) & " e4 " & integer'image(e(4)) & " e5 " & integer'image(e(5));
    report "left " & integer'image(e'left) & " right " & integer'image(e'right) & " low " & integer'image(e'low) & " high " & integer'image(e'high);
    report "length " & integer'image(e'length) & " ascending " & boolean'image(e'ascending) & " of a " & boolean'image(a'ascending);
    for i in e'low to e'high loop e(i) := e(i) + i; end loop;
    report "by index " & integer'image(e(2)) & " " & integer'image(e(3)) & " " & integer'image(e(4)) & " " & integer'image(e(5));
    d := down4(e); a := int4(d);
    report "d3 " & integer'image(d(3)) & " d0 " & integer'image(d(0)) & " a0 " & integer'image(a(0)) & " a3 " & integer'image(a(3));
    report "equal across directions " & boolean'image(d = down4(e));
    wait;
  end process;
end;

entity slicevariable is end;
architecture t of slicevariable is
  type ints is array (natural range <>) of integer;
  function img (a : ints) return string is begin
    return integer'image(a(a'left)) & " " & integer'image(a(a'left + 1)) & " " & integer'image(a(a'left + 2)) & " " & integer'image(a(a'left + 3)) & " " & integer'image(a(a'left + 4)) & " " & integer'image(a(a'left + 5));
  end;
  function imgd (a : ints) return string is begin
    return integer'image(a(5)) & " " & integer'image(a(4)) & " " & integer'image(a(3)) & " " & integer'image(a(2)) & " " & integer'image(a(1)) & " " & integer'image(a(0));
  end;
begin
  process
    variable a : ints(0 to 5) := (0, 10, 20, 30, 40, 50);
    variable d : ints(5 downto 0) := (50, 40, 30, 20, 10, 0);
    variable s : ints(0 to 2) := a(1 to 3);
    variable t : ints(0 to 1) := (0, 0);
  begin
    report "ascending 1 to 3: " & integer'image(s(0)) & " " & integer'image(s(1)) & " " & integer'image(s(2));
    s := d(4 downto 2);
    report "descending 4 to 2: " & integer'image(s(0)) & " " & integer'image(s(1)) & " " & integer'image(s(2));
    a(0 to 1) := a(4 to 5); report "slice to slice: " & img(a);
    a(2 to 4) := (1, 2, 3); report "aggregate: " & img(a);
    a(1 to 3) := a(0 to 2); report "overlapping: " & img(a);
    d(1 downto 0) := d(5 downto 4); report "descending: " & imgd(d);
    t := d(1 downto 0);
    report "equal to a slice " & boolean'image(t = d(5 downto 4)) & " " & boolean'image(t = a(1 to 2));
    wait;
  end process;
end;

entity slicesignal is end;
architecture t of slicesignal is
  type ints is array (natural range <>) of integer;
  signal a : ints(0 to 4) := (0, 10, 20, 30, 40);
  function img (a : ints) return string is begin
    return integer'image(a(0)) & " " & integer'image(a(1)) & " " & integer'image(a(2)) & " " & integer'image(a(3)) & " " & integer'image(a(4));
  end;
begin
  reader : process begin wait on a; wait for 1 ns; report "reader " & img(a); wait; end process;
  process begin
    a(1 to 2) <= (11, 21); report "written: " & img(a);
    wait for 0 fs; report "a delta later: " & img(a);
    a(0 to 1) <= a(1 to 2); a(3 to 4) <= a(0 to 1);
    wait for 0 fs; report "two slices: " & img(a);
    a(1 to 3) <= (1, 2, 3); a(2) <= 9;
    wait for 0 fs; report "slice then element: " & img(a);
    a(1 to 3) <= a(0 to 2);
    wait for 0 fs; report "overlapping: " & img(a);
    wait;
  end process;
end;

entity rows is end;
architecture t of rows is
  type row is array (0 to 2) of integer;
  type matrix is array (0 to 1) of row;
  signal m : matrix := ((1, 2, 3), (4, 5, 6));
  function img (m : matrix) return string is begin
    return integer'image(m(0)(0)) & " " & integer'image(m(0)(1)) & " " & integer'image(m(0)(2)) & " " & integer'image(m(1)(0)) & " " & integer'image(m(1)(1)) & " " & integer'image(m(1)(2));
  end;
begin
  reader : process begin wait on m; wait for 1 ns; report "reader " & img(m); wait; end process;
  process
    variable r : integer := 0; variable n : integer := 0;
  begin
    report "m02 " & integer'image(m(0)(2)) & " m10 " & integer'image(m(1)(0));
    m(1)(2) <= 60; m(0)(0) <= 10;
    wait for 0 fs; report "elements: " & img(m);
    m(0) <= m(1); m(1)(1) <= 50;
    wait for 0 fs; report "a row: " & img(m);
    m(1) <= (7, 8, 9); m(0)(2) <= m(1)(2);
    wait for 0 fs; report "aggregate row: " & img(m);
    r := 0; n := 0;
    for i in m'range loop for j in m(i)'range loop n := n + m(i)(j) * r; end loop; r := r + 1; end loop;
    report "looped " & integer'image(r) & " rows, weighted sum " & integer'image(n);
    m <= ((0, 0, 0), (1, 1, 1));
    wait for 0 fs; report "whole: " & img(m);
    wait;
  end process;
end;

use work.types_index_p.all;
entity indexcomputed is end;
architecture t of indexcomputed is
  signal a : int4 := (10, 20, 30, 40);
  signal k : integer := 1;
  signal y : integer := 0;
begin
  u : entity work.pick port map (a => a, k => k, y => y);
  process
    variable i : integer := 0;
  begin
    wait for 0 fs; report "picked " & integer'image(y);
    k <= 3; a(k) <= 21; report "k still " & integer'image(k);
    wait for 0 fs; report "a " & img(a) & " y " & integer'image(y);
    wait for 0 fs; report "y " & integer'image(y);
    a(k) <= a(k - 3) + a(k - 2); a((k + 1) / 2) <= 5; k <= k - 3;
    wait for 1 ns; report "a " & img(a) & " y " & integer'image(y);
    i := 0;
    while a(i) /= 5 loop i := i + 1; end loop;
    report "found 5 at " & integer'image(i);
    wait;
  end process;
end;

use work.types_index_p.all;
entity indexreadoutside is end;
architecture t of indexreadoutside is
begin
  process
    variable a : int4 := (10, 20, 30, 40);
    variable k : integer := 2; variable v : integer := 0;
  begin
    if k > 3 then v := a(k); end if;
    report "guarded: " & integer'image(v);
    for i in 0 to 2 loop
      k := k + 1;
      report "pass " & integer'image(i) & " reading at " & integer'image(k);
      v := a(k);
      report "read " & integer'image(v);
    end loop;
    report "not reached";
    wait;
  end process;
end;

use work.types_index_p.all;
entity indexwriteoutside is end;
architecture t of indexwriteoutside is
  signal a : down4 := (10, 20, 30, 40);
  signal k : integer := 3;
begin
  reader : process begin wait for 1 ns; report "reader at 1 ns " & integer'image(a(3)) & " " & integer'image(a(0)) & " " & integer'image(k); wait; end process;
  process begin
    a(k) <= 1; k <= 4; report "written at " & integer'image(k);
    wait for 0 fs; report "a3 " & integer'image(a(3)) & " k " & integer'image(k);
    k <= -1; report "writing with k " & integer'image(k);
    a(k) <= 2;
    report "not reached";
    wait for 2 ns; report "nor this";
    wait;
  end process;
end;

use work.types_index_p.all;
entity indexdesignoutside is end;
architecture t of indexdesignoutside is
  signal a : int4 := (10, 20, 30, 40);
  signal k : integer := 3;
  signal y : integer := 0;
begin
  u : entity work.pick port map (a => a, k => k, y => y);
  process begin
    wait for 1 ns; report "in range y " & integer'image(y);
    k <= 4; report "k written";
    wait for 0 fs; report "the index is " & integer'image(k) & " y " & integer'image(y);
    wait for 0 fs; report "not reached";
    wait for 1 ns; report "nor this";
    wait;
  end process;
end;

entity rowoutside is end;
architecture t of rowoutside is
  type row is array (0 to 2) of integer;
  type matrix is array (0 to 1) of row;
begin
  process
    variable m : matrix := ((1, 2, 3), (4, 5, 6));
    variable r : integer := 1; variable c : integer := 2;
  begin
    report "in range " & integer'image(m(r)(c));
    r := 0; c := 3; report "row " & integer'image(r) & " column " & integer'image(c);
    report "read " & integer'image(m(r)(c));
    report "not reached";
    wait;
  end process;
end;

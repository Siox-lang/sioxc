-- The twins of types_constant.siox.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
package types_constant_p is
  type pt is record x : integer; y : integer; end record;
  type ints is array (natural range <>) of integer;
  type pts is array (natural range <>) of pt;
  function fact (n : integer) return integer;
  function squares return ints;
  constant n : integer := 4;
  constant last : integer := n - 1;
  constant area : integer := n * (n + 1) / 2;
  constant fact_c : integer;
  constant big : integer;
  constant table : ints(0 to 3) := (5, 6, 7, 8);
  constant scaled : ints(0 to 1) := (n, n * 2);
  constant squares_c : ints(0 to n - 1);
  constant origin : pt := (x => 1, y => n);
  constant corners : pts(0 to 1) := ((x => 0, y => 0), (x => n, y => last));
  constant \on\ : bit := '1';
  constant seven : unsigned(n - 1 downto 0) := to_unsigned(7, n);
end package;
package body types_constant_p is
  function fact (n : integer) return integer is begin
    if n <= 1 then return 1; end if; return n * fact(n - 1);
  end;
  function squares return ints is
    variable r : ints(0 to 3) := (0, 0, 0, 0);
  begin
    for i in 0 to 3 loop r(i) := i * i; end loop;
    return r;
  end;
  constant fact_c : integer := fact(n);
  constant big : integer := fact(last) * area - n;
  constant squares_c : ints(0 to n - 1) := squares;
end package body;

use work.types_constant_p.all;
entity rom is port (addr : in integer; fixed : out integer := 0; chosen : out integer := 0; sq : out integer := 0); end;
architecture a of rom is
  constant offset : integer := 100;
  constant local : ints(0 to 3) := (offset, offset + n, offset + fact_c, offset * 2);
begin
  fixed <= table(2) + offset;
  chosen <= local(addr);
  sq <= squares_c(addr) + scaled(1);
end;

entity sized is generic (w : integer); port (top : out integer := 0; ramp : out integer := 0); end;
architecture a of sized is
  constant max : integer := w * w - 1;
  constant half : integer := (max + 1) / 2;
begin
  top <= max;
  ramp <= half + w;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
use work.types_constant_p.all;
entity constmodule is end;
architecture t of constmodule is
begin
  process
    variable v : integer := n;
  begin
    report "n " & integer'image(n) & " last " & integer'image(last) & " area " & integer'image(area);
    report "fact " & integer'image(fact_c) & " big " & integer'image(big);
    report "on " & bit'image(\on\) & " seven " & integer'image(to_integer(seven)) & " of " & integer'image(seven'length) & " bits";
    v := v + last; report "in an expression " & integer'image(v * fact_c);
    wait;
  end process;
end;

use work.types_constant_p.all;
entity consttable is end;
architecture t of consttable is
begin
  process
    variable k : integer := 1; variable n : integer := 0;
  begin
    report "table " & integer'image(table(0)) & " " & integer'image(table(last)) & " scaled " & integer'image(scaled(0)) & " " & integer'image(scaled(1));
    report "at k " & integer'image(table(k)) & " then " & integer'image(table(k + 2));
    for i in 0 to last loop n := n * 10 + squares_c(i); end loop;
    report "squares " & integer'image(n) & " length " & integer'image(squares_c'length);
    n := 0; for i in table'range loop n := n + table(i); end loop;
    report "sum " & integer'image(n);
    k := table(squares_c(1)) - table(0); report "a table indexes a table " & integer'image(k);
    wait;
  end process;
end;

use work.types_constant_p.all;
entity constrecord is end;
architecture t of constrecord is
  signal p : pt := origin;
begin
  reader : process begin wait on p; wait for 1 ns; report "reader " & integer'image(p.x) & " " & integer'image(p.y); wait; end process;
  process
    variable k : integer := 0;
  begin
    report "origin " & integer'image(origin.x) & " " & integer'image(origin.y) & " as a start " & integer'image(p.x) & " " & integer'image(p.y);
    report "corners " & integer'image(corners(0).x) & " " & integer'image(corners(0).y) & " " & integer'image(corners(1).x) & " " & integer'image(corners(1).y);
    p <= corners(1); p.y <= origin.y + corners(1).y;
    wait for 0 fs; report "assigned " & integer'image(p.x) & " " & integer'image(p.y);
    k := 0;
    p.x <= corners(k).x + corners(k + 1).x;
    wait for 0 fs; report "by a run-time index " & integer'image(p.x) & " " & integer'image(p.y);
    wait;
  end process;
end;

use work.types_constant_p.all;
entity constdesign is end;
architecture t of constdesign is
  signal addr : integer := 0; signal fixed : integer := 0; signal chosen : integer := 0; signal sq : integer := 0;
  function img (a, b, c : integer) return string is begin
    return integer'image(a) & " " & integer'image(b) & " " & integer'image(c);
  end;
begin
  u : entity work.rom port map (addr => addr, fixed => fixed, chosen => chosen, sq => sq);
  process begin
    report "at start " & img(fixed, chosen, sq);
    wait for 0 fs; report "a delta later " & img(fixed, chosen, sq);
    addr <= 2; wait for 0 fs; report "addr written " & img(fixed, chosen, sq);
    wait for 0 fs; report "a delta later " & img(fixed, chosen, sq);
    addr <= last; wait for 1 ns; report "last " & img(fixed, chosen, sq);
    wait;
  end process;
end;

use work.types_constant_p.all;
entity constgeneric is end;
architecture t of constgeneric is
  signal t3 : integer := 0; signal r3 : integer := 0; signal t8 : integer := 0; signal r8 : integer := 0;
begin
  a : entity work.sized generic map (w => 3) port map (top => t3, ramp => r3);
  b : entity work.sized generic map (w => n * 2) port map (top => t8, ramp => r8);
  process begin
    report "at start " & integer'image(t3) & " " & integer'image(r3) & " " & integer'image(t8) & " " & integer'image(r8);
    wait for 0 fs; report "a delta later " & integer'image(t3) & " " & integer'image(r3) & " " & integer'image(t8) & " " & integer'image(r8);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
use work.types_constant_p.all;
entity constbounds is end;
architecture t of constbounds is
  signal a : ints(0 to n - 1) := table;
  signal s : unsigned(n - 1 downto 0) := seven;
begin
  reader : process begin
    wait on a; wait for 1 ns;
    report "reader " & integer'image(a(0)) & " " & integer'image(a(1)) & " " & integer'image(a(2)) & " " & integer'image(a(last));
    wait;
  end process;
  process begin
    report "starts as " & integer'image(a(0)) & " " & integer'image(a(1)) & " " & integer'image(a(2)) & " " & integer'image(a(last)) & " and " & integer'image(to_integer(s));
    for i in 0 to last loop a(i) <= a(last - i) + squares_c(i); end loop;
    report "length " & integer'image(a'length) & " high " & integer'image(a'high);
    wait for 0 fs; report "after the loop " & integer'image(a(0)) & " " & integer'image(a(1)) & " " & integer'image(a(2)) & " " & integer'image(a(3));
    s <= s + seven + seven; wait for 0 fs; report "wraps in " & integer'image(s'length) & " bits to " & integer'image(to_integer(s));
    wait;
  end process;
end;

use work.types_constant_p.all;
entity namehides is end;
architecture t of namehides is
  signal x : integer := 1;
begin
  reader : process begin wait for 1 ns; report "the signal is " & integer'image(x) & " and the constant " & integer'image(last); wait; end process;
  process
    variable x : integer := 5; variable last : integer := 40;
  begin
    x := x + last; report "the variable is " & integer'image(x) & " at once";
    wait for 2 ns; report "still " & integer'image(x) & " and " & integer'image(last);
    wait;
  end process;
end;

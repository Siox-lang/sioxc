-- The twins of types_record.siox.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
package types_record_p is
  type pt is record x : integer; y : integer; end record;
  type seg is record a : pt; b : pt; \on\ : bit; end record;
  type word is record tag : bit; data : unsigned(7 downto 0); end record;
  type pt_array is array (0 to 2) of pt;
  type int3 is array (0 to 2) of integer;
  type crate is record tag : bit; xs : int3; p : pt; end record;
  function mirror (p : pt) return pt;
  function shifted (p : pt; by : integer) return pt;
end package;
package body types_record_p is
  function mirror (p : pt) return pt is begin return (x => p.y, y => p.x); end;
  function shifted (p : pt; by : integer) return pt is
    variable q : pt := p;
  begin q.x := q.x + by; return q; end;
end package body;

use work.types_record_p.all;
entity swap is port (p : in pt; q : out pt := (0, 0)); end;
architecture a of swap is begin q.x <= p.y; q.y <= p.x; end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
use work.types_record_p.all;
entity hold is port (clk : in bit; d : in word; q : out word := (tag => '0', data => x"00")); end;
architecture a of hold is
  signal r : word := (tag => '0', data => x"00");
begin
  process (clk) begin if clk'event and clk = '1' then r <= d; end if; end process;
  q <= r;
end;

use work.types_record_p.all;
entity events is port (p : in pt; whole : out integer := 0; xs : out integer := 0; ys : out integer := 0); end;
architecture a of events is
  signal a : integer := 0; signal b : integer := 0; signal c : integer := 0;
begin
  process (p) begin if p'event then a <= a + 1; end if; end process;
  process (p.x) begin if p.x'event then b <= b + 1; end if; end process;
  process (p.y) begin if p.y'event then c <= c + 1; end if; end process;
  whole <= a; xs <= b; ys <= c;
end;

use work.types_record_p.all;
entity fieldwrite is end;
architecture t of fieldwrite is
  signal p : pt := (x => 1, y => 2);
begin
  reader : process begin wait on p; wait for 1 ns; report "reader " & integer'image(p.x) & " " & integer'image(p.y); wait; end process;
  process begin
    p.x <= 5; report "written x: " & integer'image(p.x) & " " & integer'image(p.y);
    wait for 0 fs; report "a delta later: " & integer'image(p.x) & " " & integer'image(p.y);
    p.y <= 7; wait for 0 fs; report "then y: " & integer'image(p.x) & " " & integer'image(p.y);
    p.x <= p.y; p.y <= p.x; report "both written: " & integer'image(p.x) & " " & integer'image(p.y);
    wait for 0 fs; report "swapped in one delta: " & integer'image(p.x) & " " & integer'image(p.y);
    p.x <= 1; p.x <= 2; wait for 0 fs; report "one field twice: " & integer'image(p.x) & " " & integer'image(p.y);
    wait;
  end process;
end;

use work.types_record_p.all;
entity wholewrite is end;
architecture t of wholewrite is
  signal p : pt := (x => 1, y => 2);
  signal q : pt := (x => 0, y => 0);
begin
  reader : process begin wait on q; wait for 1 ns; report "reader " & integer'image(p.x) & " " & integer'image(p.y) & " " & integer'image(q.x) & " " & integer'image(q.y); wait; end process;
  process begin
    q <= p; report "copied, still " & integer'image(q.x) & " " & integer'image(q.y);
    wait for 0 fs; report "a delta later " & integer'image(q.x) & " " & integer'image(q.y);
    q <= (x => 30, y => 40); q.x <= 9;
    wait for 0 fs; report "aggregate then field " & integer'image(q.x) & " " & integer'image(q.y);
    q.y <= 8; q <= (x => 50, y => 60);
    wait for 0 fs; report "field then aggregate " & integer'image(q.x) & " " & integer'image(q.y);
    p <= q; q <= p;
    wait for 0 fs; report "exchanged p " & integer'image(p.x) & " " & integer'image(p.y) & " q " & integer'image(q.x) & " " & integer'image(q.y);
    wait;
  end process;
end;

use work.types_record_p.all;
entity recordvariable is end;
architecture t of recordvariable is
begin
  process
    variable p : pt := (x => 1, y => 2);
    variable q : pt := (x => 0, y => 0);
  begin
    q := p; report "copied at once " & integer'image(q.x) & " " & integer'image(q.y);
    q.x := 9; report "the copy " & integer'image(q.x) & " " & integer'image(q.y) & " the first " & integer'image(p.x) & " " & integer'image(p.y);
    p.x := p.y; p.y := p.x; report "in order " & integer'image(p.x) & " " & integer'image(p.y);
    p := (x => q.y, y => q.x); report "aggregate " & integer'image(p.x) & " " & integer'image(p.y);
    report "equal " & boolean'image(p = q) & " unequal " & boolean'image(p /= q);
    q := p; report "equal " & boolean'image(p = q) & " unequal " & boolean'image(p /= q);
    wait;
  end process;
end;

use work.types_record_p.all;
entity recordport is end;
architecture t of recordport is
  signal p : pt := (x => 1, y => 2);
  signal q : pt := (x => 0, y => 0);
begin
  u : entity work.swap port map (p => p, q => q);
  process begin
    report "at start q " & integer'image(q.x) & " " & integer'image(q.y);
    wait for 0 fs; report "a delta later q " & integer'image(q.x) & " " & integer'image(q.y);
    p.x <= 7;
    wait for 0 fs; report "p " & integer'image(p.x) & " " & integer'image(p.y) & " q " & integer'image(q.x) & " " & integer'image(q.y);
    wait for 0 fs; report "p " & integer'image(p.x) & " " & integer'image(p.y) & " q " & integer'image(q.x) & " " & integer'image(q.y);
    p <= (x => 3, y => 4);
    wait for 1 ns; report "p " & integer'image(p.x) & " " & integer'image(p.y) & " q " & integer'image(q.x) & " " & integer'image(q.y);
    wait;
  end process;
end;

use work.types_record_p.all;
entity recordnested is end;
architecture t of recordnested is
  signal s : seg := (a => (x => 1, y => 2), b => (x => 3, y => 4), \on\ => '0');
  function img (s : seg) return string is begin
    return integer'image(s.a.x) & " " & integer'image(s.a.y) & " " & integer'image(s.b.x) & " " & integer'image(s.b.y) & " " & bit'image(s.\on\);
  end;
begin
  reader : process begin wait on s; wait for 1 ns; report "reader " & img(s); wait; end process;
  process begin
    s.a.y <= 20; s.\on\ <= '1';
    report "written: " & img(s);
    wait for 0 fs; report "a delta later: " & img(s);
    s.b <= s.a; s.a.x <= 9;
    wait for 0 fs; report "inner record: " & img(s);
    s.b <= (x => 5, y => 6); s.b.y <= 7;
    wait for 0 fs; report "inner aggregate: " & img(s);
    wait;
  end process;
end;

use work.types_record_p.all;
entity recordarray is end;
architecture t of recordarray is
  signal ps : pt_array := ((x => 1, y => 2), (x => 3, y => 4), (x => 5, y => 6));
  signal k : integer := 1;
  function img (ps : pt_array) return string is begin
    return integer'image(ps(0).x) & " " & integer'image(ps(0).y) & " " & integer'image(ps(1).x) & " " & integer'image(ps(1).y) & " " & integer'image(ps(2).x) & " " & integer'image(ps(2).y);
  end;
begin
  reader : process begin wait on ps; wait for 1 ns; report "reader " & integer'image(ps(2).x) & " " & integer'image(ps(2).y) & " k " & integer'image(k); wait; end process;
  process begin
    ps(1).y <= 40; report "written: " & integer'image(ps(1).x) & " " & integer'image(ps(1).y);
    wait for 0 fs; report "a delta later: " & img(ps);
    ps(0) <= ps(2); ps(2) <= (x => 7, y => 8);
    wait for 0 fs; report "elements: " & img(ps);
    ps(k).x <= ps(k - 1).x + ps(k + 1).y; k <= 2;
    wait for 0 fs; report "computed index: " & img(ps);
    ps(k).x <= 0;
    wait for 0 fs; report "after k changed: " & img(ps);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
use work.types_record_p.all;
entity recordvector is end;
architecture t of recordvector is
  signal clk : bit := '0';
  signal d : word := (tag => '0', data => x"00");
  signal q : word := (tag => '0', data => x"00");
begin
  u : entity work.hold port map (clk => clk, d => d, q => q);
  process begin
    d.data <= to_unsigned(250, 8); d.tag <= '1';
    wait for 1 ns; report "before the edge " & bit'image(q.tag) & " " & integer'image(to_integer(q.data));
    clk <= '1'; wait for 0 fs; wait for 0 fs; report "a delta after the edge " & bit'image(q.tag) & " " & integer'image(to_integer(q.data));
    wait for 0 fs; report "two after " & bit'image(q.tag) & " " & integer'image(to_integer(q.data));
    d.data <= d.data + 10; d.data(0) <= '1';
    wait for 1 ns; report "d wraps to " & integer'image(to_integer(d.data)) & " bit 7 " & std_logic'image(d.data(7));
    clk <= '0'; wait for 1 ns; report "falling edge " & bit'image(q.tag) & " " & integer'image(to_integer(q.data));
    d.tag <= '0'; clk <= '1'; wait for 1 ns; report "next edge " & bit'image(q.tag) & " " & integer'image(to_integer(q.data));
    wait;
  end process;
end;

use work.types_record_p.all;
entity recordevent is end;
architecture t of recordevent is
  signal p : pt := (x => 1, y => 2);
  signal whole : integer := 0; signal xs : integer := 0; signal ys : integer := 0;
  function img (whole, xs, ys : integer) return string is begin
    return "whole " & integer'image(whole) & " x " & integer'image(xs) & " y " & integer'image(ys);
  end;
begin
  u : entity work.events port map (p => p, whole => whole, xs => xs, ys => ys);
  process begin
    wait for 1 ns; report "at first: " & img(whole, xs, ys);
    p.x <= 5;
    wait for 1 ns; report "x written: " & img(whole, xs, ys);
    p.y <= 2;
    wait for 1 ns; report "y the same: " & img(whole, xs, ys);
    p.x <= 6; p.y <= 7;
    wait for 1 ns; report "both in one delta: " & img(whole, xs, ys);
    p <= (x => 6, y => 8);
    wait for 1 ns; report "aggregate, y new: " & img(whole, xs, ys);
    p <= (x => 6, y => 8);
    wait for 1 ns; report "aggregate, the same: " & img(whole, xs, ys);
    wait;
  end process;
end;

use work.types_record_p.all;
entity latch is port (clk : in bit; d : in pt; q : out pt := (0, 0); m : out pt := (0, 0)); end;
architecture a of latch is
  signal r : pt := (x => 0, y => 0);
begin
  process (clk) begin if clk'event and clk = '1' then r <= d; r.y <= r.x + 100; end if; end process;
  q <= r;
  m <= shifted(mirror(mirror(d)), 1);
end;

use work.types_record_p.all;
entity recorddesign is end;
architecture t of recorddesign is
  signal clk : bit := '0';
  signal d : pt := (x => 1, y => 2); signal q : pt := (x => 0, y => 0); signal m : pt := (x => 0, y => 0);
  function img (q, m : pt) return string is begin
    return "q " & integer'image(q.x) & " " & integer'image(q.y) & " m " & integer'image(m.x) & " " & integer'image(m.y);
  end;
begin
  u : entity work.latch port map (clk => clk, d => d, q => q, m => m);
  process begin
    report "at start m " & integer'image(m.x) & " " & integer'image(m.y);
    wait for 0 fs; report "a delta later m " & integer'image(m.x) & " " & integer'image(m.y);
    clk <= '1'; wait for 1 ns; report "first edge " & img(q, m);
    clk <= '0'; d.x <= 7; wait for 1 ns; report "d written " & img(q, m);
    clk <= '1'; wait for 1 ns; report "second edge " & img(q, m);
    wait;
  end process;
end;

use work.types_record_p.all;
entity recordwitharray is end;
architecture t of recordwitharray is
  signal b : crate := (tag => '0', xs => (1, 2, 3), p => (x => 4, y => 5));
  function img (b : crate) return string is begin
    return bit'image(b.tag) & " " & integer'image(b.xs(0)) & " " & integer'image(b.xs(1)) & " " & integer'image(b.xs(2)) & " " & integer'image(b.p.x) & " " & integer'image(b.p.y);
  end;
begin
  reader : process begin wait on b; wait for 1 ns; report "reader " & img(b); wait; end process;
  process
    variable k : integer := 2;
  begin
    b.xs(1) <= 20; b.p.y <= 50; report "written, still " & integer'image(b.xs(1)) & " " & integer'image(b.p.y);
    wait for 0 fs; report "a delta later " & img(b);
    b.xs <= (7, 8, 9); b.xs(k) <= b.xs(k - 2); b.tag <= '1';
    wait for 0 fs; report "array field " & img(b);
    b.xs(0) <= b.xs(2); b.xs(2) <= b.xs(0); b.p <= (x => b.xs(1), y => b.p.x);
    wait for 0 fs; report "exchanged " & img(b);
    wait;
  end process;
end;

-- The twins of types_subprogram.siox.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
package types_subprogram_p is
  type pt is record x : integer; y : integer; end record;
  type ints is array (natural range <>) of integer;
  subtype int3 is ints(0 to 2);
  function clamp (v, lo, hi : integer) return integer;
  function poly (x, a, b, c : integer) return integer;
  function fact (n : integer) return integer;
  function fib (n : integer) return integer;
  function gcd (a, b : integer) return integer;
  function even (n : integer) return boolean;
  function odd (n : integer) return boolean;
  function ones (v : unsigned(7 downto 0)) return integer;
  function flip (v : unsigned(7 downto 0)) return unsigned;
  function mirror (p : pt) return pt;
  function span (p, q : pt) return integer;
  function total (xs : ints) return integer;
  function firsts (n : integer) return int3;
  function small (v : integer) return integer;
  procedure bump (variable n : inout integer; by : in integer);
  procedure bump_s (signal n : inout integer; by : in integer);
  procedure twice_more (variable n : inout integer; v : in integer);
  procedure set_both (signal a, b : out integer; v : in integer);
  procedure twice_more_s (signal n : inout integer; v : in integer);
  type int4 is array (0 to 3) of integer;
  function find (xs : int4; v : integer) return integer;
  procedure exchange (variable a, b : inout integer);
  procedure exchange_s (signal a, b : inout integer);
  procedure divide (a, b : in integer; variable q, r : inout integer);
  procedure move_x (variable p : inout pt; by : in integer);
  procedure pulse (signal s : out bit; signal n : inout integer);
  procedure show_later (v : in integer);
end package;
package body types_subprogram_p is
  function clamp (v, lo, hi : integer) return integer is begin
    if v < lo then return lo; end if;
    if v > hi then return hi; end if;
    return v;
  end;
  function poly (x, a, b, c : integer) return integer is
    variable t : integer := a * x;
    variable u : integer := 0;
  begin
    t := t + b;
    u := t * x;
    return u + c;
  end;
  function fact (n : integer) return integer is begin
    if n <= 1 then return 1; end if; return n * fact(n - 1);
  end;
  function fib (n : integer) return integer is begin
    if n < 2 then return n; end if; return fib(n - 1) + fib(n - 2);
  end;
  function gcd (a, b : integer) return integer is begin
    if b = 0 then return a; end if; return gcd(b, a rem b);
  end;
  function even (n : integer) return boolean is begin
    if n = 0 then return true; end if; return odd(n - 1);
  end;
  function odd (n : integer) return boolean is begin
    if n = 0 then return false; end if; return even(n - 1);
  end;
  function ones (v : unsigned(7 downto 0)) return integer is
    variable n : integer := 0;
  begin
    for i in 0 to 7 loop if v(i) = '1' then n := n + 1; end if; end loop;
    return n;
  end;
  function flip (v : unsigned(7 downto 0)) return unsigned is
    variable r : unsigned(7 downto 0) := x"00";
  begin
    for i in 0 to 7 loop r(i) := v(7 - i); end loop;
    return r;
  end;
  function mirror (p : pt) return pt is begin return (x => p.y, y => p.x); end;
  function span (p, q : pt) return integer is begin
    return clamp(q.x - p.x, 0, 100) + clamp(q.y - p.y, 0, 100);
  end;
  function total (xs : ints) return integer is
    variable s : integer := 0;
  begin
    for i in xs'range loop s := s + xs(i); end loop;
    return s * 10 + xs'length;
  end;
  function firsts (n : integer) return int3 is begin return (n, n + 1, n + 2); end;
  function small (v : integer) return integer is begin
    assert v < 10 report "not small" severity failure; return v + 1;
  end;
  procedure bump (variable n : inout integer; by : in integer) is begin n := n + by; end;
  procedure bump_s (signal n : inout integer; by : in integer) is begin n <= n + by; end;
  procedure twice_more (variable n : inout integer; v : in integer) is begin n := n + v; n := n + v; end;
  procedure set_both (signal a, b : out integer; v : in integer) is begin a <= v; b <= v + 1; end;
  procedure twice_more_s (signal n : inout integer; v : in integer) is begin n <= n + v; n <= n + v; end;
  function find (xs : int4; v : integer) return integer is begin
    for i in 0 to 3 loop if xs(i) = v then return i; end if; end loop;
    return -1;
  end;
  procedure exchange (variable a, b : inout integer) is
    variable t : integer := a;
  begin a := b; b := t; end;
  procedure exchange_s (signal a, b : inout integer) is
    variable t : integer := a;
  begin a <= b; b <= t; end;
  procedure divide (a, b : in integer; variable q, r : inout integer) is begin
    if b = 0 then q := -1; return; end if;
    q := a / b; r := a rem b;
  end;
  procedure move_x (variable p : inout pt; by : in integer) is begin p.x := p.x + by; end;
  procedure pulse (signal s : out bit; signal n : inout integer) is begin
    s <= '1'; n <= n + 1; wait for 2 ns; s <= '0'; n <= n + 1;
  end;
  procedure show_later (v : in integer) is begin
    wait for 2 ns; report "the parameter is " & integer'image(v);
  end;
end package body;

entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;

use work.types_subprogram_p.all;
entity fnplain is end;
architecture t of fnplain is
begin
  process
    variable v : integer := 7;
  begin
    report "clamp " & integer'image(clamp(v, 0, 5)) & " " & integer'image(clamp(v, 8, 9)) & " " & integer'image(clamp(v, 0, 9));
    report "poly " & integer'image(poly(2, 3, 4, 5)) & " " & integer'image(poly(v, 1, 0, -v));
    report "poly again " & integer'image(poly(2, 3, 4, 5));
    v := clamp(poly(v, 1, 1, 1), -100, 50) + clamp(-v, -3, 3);
    report "nested " & integer'image(v);
    wait;
  end process;
end;

use work.types_subprogram_p.all;
entity fnrecursive is end;
architecture t of fnrecursive is
begin
  process begin
    report "fact " & integer'image(fact(0)) & " " & integer'image(fact(1)) & " " & integer'image(fact(6));
    report "fib " & integer'image(fib(1)) & " " & integer'image(fib(7)) & " " & integer'image(fib(12));
    report "gcd " & integer'image(gcd(48, 18)) & " " & integer'image(gcd(17, 5)) & " " & integer'image(gcd(0, 9));
    report "each calls the other: even " & boolean'image(even(10)) & " " & boolean'image(even(7)) & " odd " & boolean'image(odd(7));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
use work.types_subprogram_p.all;
entity fncomposite is end;
architecture t of fncomposite is
begin
  process
    variable v : unsigned(7 downto 0) := "10110000";
    variable p : pt := (x => 1, y => 5);
    variable q : pt := (x => 0, y => 0);
    variable f : int3 := (0, 0, 0);
  begin
    report "ones " & integer'image(ones(v)) & " flipped " & integer'image(to_integer(flip(v))) & " ones " & integer'image(ones(flip(v)));
    q := mirror(p);
    report "mirror " & integer'image(q.x) & " " & integer'image(q.y) & " of " & integer'image(p.x) & " " & integer'image(p.y);
    report "span " & integer'image(span(p, q)) & " " & integer'image(span(q, p));
    report "total " & integer'image(total((1, 2, 3))) & " " & integer'image(total((4, 5, 6, 7, 8)));
    f := firsts(4);
    report "firsts " & integer'image(f(0)) & " " & integer'image(f(1)) & " " & integer'image(f(2)) & " total " & integer'image(total(firsts(1)));
    wait;
  end process;
end;

use work.types_subprogram_p.all;
entity fnconcurrent is end;
architecture t of fnconcurrent is
  signal v : integer := 20; signal lo : integer := 0; signal hi : integer := 9;
  signal y : integer := 0; signal z : integer := 0;
begin
  y <= clamp(v, lo, hi);
  u : entity work.inc port map (a => clamp(v, lo, y), y => z);
  process begin
    report "at start y " & integer'image(y) & " z " & integer'image(z);
    wait for 0 fs; report "a delta later y " & integer'image(y);
    wait for 0 fs; report "two later y " & integer'image(y) & " z " & integer'image(z);
    wait for 0 fs; report "three later y " & integer'image(y) & " z " & integer'image(z);
    hi <= 30; wait for 1 ns; report "hi raised y " & integer'image(y) & " z " & integer'image(z);
    lo <= 25; v <= 12; wait for 0 fs; wait for 0 fs; report "lo raised, v lowered: y " & integer'image(y) & " z " & integer'image(z);
    wait for 1 ns; report "settled y " & integer'image(y) & " z " & integer'image(z);
    wait;
  end process;
end;

use work.types_subprogram_p.all;
entity fnasserts is end;
architecture t of fnasserts is
begin
  process
    variable v : integer := 3;
  begin
    v := small(v) + small(v + 1); report "small twice " & integer'image(v);
    wait for 1 ns;
    v := small(v) + small(v + 1); report "not reached " & integer'image(v);
    wait for 1 ns; report "nor this";
    wait;
  end process;
end;

use work.types_subprogram_p.all;
entity procvariable is end;
architecture t of procvariable is
begin
  process
    variable a : integer := 1; variable b : integer := 5; variable q : integer := 0; variable r : integer := 0;
    variable p : pt := (x => 1, y => 2);
    variable xs : int3 := (1, 2, 3); variable k : integer := 1;
  begin
    bump(a, 4); report "bumped " & integer'image(a);
    bump(a, a); report "by itself " & integer'image(a);
    twice_more(a, 3); report "twice more " & integer'image(a);
    exchange(a, b); report "exchanged " & integer'image(a) & " " & integer'image(b);
    divide(a, 3, q, r); report "divided " & integer'image(q) & " " & integer'image(r);
    divide(a, 0, q, r); report "early return " & integer'image(q) & " " & integer'image(r);
    move_x(p, 10); move_x(p, p.x); report "one field " & integer'image(p.x) & " " & integer'image(p.y);
    bump(xs(k), 10); bump(xs(k + 1), xs(k)); report "elements " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    for i in 0 to 2 loop bump(xs(i), i); bump(k, xs(i)); end loop;
    report "in a loop " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2)) & " sum " & integer'image(k);
    wait;
  end process;
end;

use work.types_subprogram_p.all;
entity procsignal is end;
architecture t of procsignal is
  signal a : integer := 1; signal b : integer := 5;
begin
  reader : process begin wait on a; wait for 1 ns; report "reader " & integer'image(a) & " " & integer'image(b); wait; end process;
  process begin
    bump_s(a, 4); report "bumped, still " & integer'image(a);
    wait for 0 fs; report "a delta later " & integer'image(a);
    bump_s(a, 1); bump_s(a, 2); wait for 0 fs; report "twice in one delta " & integer'image(a);
    set_both(a, b, a + b); report "both set, still " & integer'image(a) & " " & integer'image(b);
    wait for 0 fs; report "a delta later " & integer'image(a) & " " & integer'image(b);
    exchange_s(a, b); report "exchanged, still " & integer'image(a) & " " & integer'image(b);
    wait for 0 fs; report "a delta later " & integer'image(a) & " " & integer'image(b);
    wait;
  end process;
end;

use work.types_subprogram_p.all;
entity procwaits is end;
architecture t of procwaits is
  signal s : bit := '0'; signal n : integer := 0; signal v : integer := 1;
begin
  reader : process begin
    wait on s; report "s rose to " & bit'image(s) & " n " & integer'image(n);
    wait on s; report "s fell to " & bit'image(s) & " n " & integer'image(n);
    wait;
  end process;
  other : process begin wait for 4 ns; v <= 2; wait for 2 ns; v <= 3; wait; end process;
  process begin
    pulse(s, n); report "returned with s " & bit'image(s) & " n " & integer'image(n);
    wait for 1 ns; report "a time later s " & bit'image(s) & " n " & integer'image(n) & " v " & integer'image(v);
    show_later(v + 0); report "v is " & integer'image(v);
    show_later(v * 10); report "v is " & integer'image(v);
    wait;
  end process;
end;

use work.types_subprogram_p.all;
entity finder is port (a : in int4; v : in integer; at : out integer := 0); end;
architecture a of finder is begin at <= find(a, v); end;

use work.types_subprogram_p.all;
entity fnloopreturn is end;
architecture t of fnloopreturn is
  signal a : int4 := (4, 7, 9, 7); signal v : integer := 7; signal at : integer := 0;
begin
  u : entity work.finder port map (a => a, v => v, at => at);
  process
    variable xs : int4 := (4, 7, 9, 7);
  begin
    report "found " & integer'image(find(xs, 7)) & " " & integer'image(find(xs, 4)) & " " & integer'image(find(xs, 5));
    wait for 1 ns; report "design " & integer'image(at);
    v <= 9; wait for 1 ns; report "design " & integer'image(at);
    a(0) <= 9; wait for 1 ns; report "design " & integer'image(at);
    v <= 1; wait for 1 ns; report "design " & integer'image(at);
    wait;
  end process;
end;

use work.types_subprogram_p.all;
entity sums is port (clk : in bit; a : out integer := 0; b : out integer := 0); end;
architecture a of sums is
  signal r : integer := 0; signal s : integer := 0;
begin
  process (clk) begin
    if clk'event and clk = '1' then bump_s(r, 1); bump_s(r, 2); twice_more_s(s, 10); end if;
  end process;
  a <= r; b <= s;
end;

entity procdesign is end;
architecture t of procdesign is
  signal clk : bit := '0'; signal a : integer := 0; signal b : integer := 0;
begin
  u : entity work.sums port map (clk => clk, a => a, b => b);
  process begin
    for i in 1 to 3 loop
      clk <= '1'; wait for 1 ns; report "edge " & integer'image(i) & " a " & integer'image(a) & " b " & integer'image(b);
      clk <= '0'; wait for 1 ns;
    end loop;
    wait;
  end process;
end;

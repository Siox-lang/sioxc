-- Signals with parts (a vector, an array, a record): a write to one element or field, the
-- event of the whole, two writes to parts in one delta cycle, events and old values of one
-- element or field read in a design, and two processes that each drive their own elements.
package signals_composite_p is
  type ints3 is array (0 to 2) of integer;
  type ints4 is array (0 to 3) of integer;
  type pair is record a : integer; b : bit; end record;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity vecevents is port (v : in unsigned(3 downto 0); n : out integer := 0); end;
architecture x of vecevents is begin
  process (v) begin if v'event then n <= n + 1; end if; end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity vectorelement is end;
architecture t of vectorelement is
  signal v : unsigned(3 downto 0) := "0000"; signal n : integer := 0;
  function show (v : unsigned(3 downto 0)) return string is begin
    return std_logic'image(v(3)) & std_logic'image(v(2)) & std_logic'image(v(1)) & std_logic'image(v(0));
  end;
begin
  u : entity work.vecevents port map (v => v, n => n);
  process begin
    wait for 1 ns; v(0) <= '1'; v(3) <= '1'; report "written " & show(v);
    wait for 0 fs; report "delta 1 " & show(v) & " event " & boolean'image(v'event);
    wait for 1 ns; report "counted " & integer'image(n);
    v <= "1001"; wait for 0 fs; report "the same value: event " & boolean'image(v'event);
    wait for 1 ns; v(1) <= '1'; v <= "0000"; v(2) <= '1';
    wait for 0 fs; report "element, whole, element: " & show(v) & " event " & boolean'image(v'event);
    wait for 1 ns; report "counted " & integer'image(n);
    wait;
  end process;
end;

use work.signals_composite_p.all;
entity arrevents is port (xs : in ints3; n : out integer := 0; n1 : out integer := 0; was : out integer := 0); end;
architecture x of arrevents is begin
  process (xs) begin
    if xs'event then n <= n + 1; end if;
    if xs(1)'event then n1 <= n1 + 1; was <= xs(1)'last_value; end if;
  end process;
end;

use work.signals_composite_p.all;
entity arrayelement is end;
architecture t of arrayelement is
  signal xs : ints3 := (1, 2, 3); signal n : integer := 0; signal n1 : integer := 0; signal was : integer := 0;
  function show (xs : ints3) return string is begin
    return integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
  end;
  function counts (n, n1, was : integer) return string is begin
    return "whole " & integer'image(n) & " element " & integer'image(n1) & " was " & integer'image(was);
  end;
begin
  u : entity work.arrevents port map (xs => xs, n => n, n1 => n1, was => was);
  process begin
    wait for 1 ns; xs(0) <= 10; report "written " & show(xs);
    wait for 0 fs; report "delta 1 " & show(xs) & " event " & boolean'image(xs'event);
    wait for 1 ns; report counts(n, n1, was);
    xs(1) <= 20; xs(2) <= 30;
    wait for 0 fs; report "delta 1 " & show(xs) & " event " & boolean'image(xs'event);
    wait for 1 ns; report counts(n, n1, was);
    xs(1) <= 21;
    wait for 1 ns; report counts(n, n1, was);
    xs(1) <= 21; xs(0) <= 10;
    wait for 1 ns; report "the same values: " & counts(n, n1, was);
    wait;
  end process;
end;

use work.signals_composite_p.all;
entity recordfield is end;
architecture t of recordfield is
  signal p : pair := (a => 1, b => '0'); signal seen : integer := 0;
begin
  process begin
    wait for 1 ns; p.a <= 5; report "written a " & integer'image(p.a) & " b " & bit'image(p.b);
    wait for 0 fs; report "delta 1 a " & integer'image(p.a) & " b " & bit'image(p.b) & " event " & boolean'image(p'event);
    wait for 0 fs; report "delta 2 event " & boolean'image(p'event);
    wait for 1 ns; p.b <= '1';
    wait for 0 fs; report "delta 1 a " & integer'image(p.a) & " b " & bit'image(p.b) & " event " & boolean'image(p'event);
    wait for 1 ns; report "woken " & integer'image(seen);
    wait;
  end process;
  process begin wait on p; seen <= seen + 1; wait on p; seen <= seen + 1; wait; end process;
end;

use work.signals_composite_p.all;
entity recevents is port (p : in pair; n : out integer := 0; na : out integer := 0; was : out integer := 0); end;
architecture x of recevents is begin
  process (p) begin
    if p'event then n <= n + 1; end if;
    if p.a'event then na <= na + 1; was <= p.a'last_value; end if;
  end process;
end;

use work.signals_composite_p.all;
entity recordindesign is end;
architecture t of recordindesign is
  signal p : pair := (a => 1, b => '0'); signal n : integer := 0; signal na : integer := 0; signal was : integer := 0;
  function counts (n, na, was : integer) return string is begin
    return "whole " & integer'image(n) & " field " & integer'image(na) & " was " & integer'image(was);
  end;
begin
  u : entity work.recevents port map (p => p, n => n, na => na, was => was);
  process begin
    wait for 1 ns; p.b <= '1';
    wait for 1 ns; report "b: " & counts(n, na, was);
    p.a <= 5;
    wait for 1 ns; report "a: " & counts(n, na, was);
    p.a <= 6; p.b <= '0';
    wait for 1 ns; report "both: " & counts(n, na, was);
    p <= (a => 6, b => '0');
    wait for 1 ns; report "the same record: " & counts(n, na, was);
    wait;
  end process;
end;

use work.signals_composite_p.all;
entity halves is port (a : in integer; b : in integer; xs : out ints4 := (0, 0, 0, 0); n : out integer := 0); end;
architecture x of halves is begin
  process (a) begin xs(0) <= a; xs(1) <= a + 1; end process;
  process (b) begin xs(2) <= b; xs(3) <= b + 1; end process;
  process (xs) begin if xs'event then n <= n + 1; end if; end process;
end;

use work.signals_composite_p.all;
entity driversperelement is end;
architecture t of driversperelement is
  signal a : integer := 1; signal b : integer := 5; signal xs : ints4 := (0, 0, 0, 0); signal n : integer := 0;
  function show (xs : ints4) return string is begin
    return integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2)) & " " & integer'image(xs(3));
  end;
begin
  u : entity work.halves port map (a => a, b => b, xs => xs, n => n);
  process begin
    report "start " & show(xs);
    wait for 0 fs; report "delta 1 " & show(xs);
    wait for 1 ns; report "counted " & integer'image(n);
    a <= 2; wait for 1 ns; report "a: " & show(xs) & " counted " & integer'image(n);
    a <= 3; b <= 7; wait for 1 ns; report "both: " & show(xs) & " counted " & integer'image(n);
    wait;
  end process;
end;

use work.signals_composite_p.all;
entity ripple is port (a : in integer; xs : out ints3 := (0, 0, 0)); end;
architecture x of ripple is begin xs(0) <= a; xs(1) <= xs(0) + 1; xs(2) <= xs(1) + 1; end;

use work.signals_composite_p.all;
entity chainalongarray is end;
architecture t of chainalongarray is
  signal a : integer := 0; signal xs : ints3 := (0, 0, 0);
  function show (xs : ints3) return string is begin
    return integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
  end;
begin
  u : entity work.ripple port map (a => a, xs => xs);
  process begin
    wait for 1 ns; a <= 10; report "written " & show(xs);
    wait for 0 fs; report "delta 1 " & show(xs);
    wait for 0 fs; report "delta 2 " & show(xs);
    wait for 0 fs; report "delta 3 " & show(xs);
    wait for 0 fs; report "delta 4 " & show(xs);
    wait;
  end process;
end;

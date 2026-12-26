-- The twins of types_enum.siox.
package types_enum_p is
  type state is (idle, start, shift, done);
  type cell is record s : state; b : bit; end record;
  type states is array (0 to 2) of state;
  function after_it (s : state) return state;
end package;
package body types_enum_p is
  function after_it (s : state) return state is begin
    if s = done then return idle; end if;
    if s = idle then return start; end if;
    if s = start then return shift; end if;
    return done;
  end;
end package body;

use work.types_enum_p.all;
entity step is port (s : in state; n : out state := idle); end;
architecture a of step is begin
  with s select n <= start when idle, shift when start, done when shift, idle when done;
end;

use work.types_enum_p.all;
entity fsm is port (clk : in bit; go : in bit; s : out state := idle); end;
architecture a of fsm is
  signal r : state := idle;
begin
  process (clk) begin
    if clk'event and clk = '1' then
      case r is
        when idle => if go = '1' then r <= start; end if;
        when start => r <= shift;
        when shift => r <= done;
        when done => r <= idle;
      end case;
    end if;
  end process;
  s <= r;
end;

use work.types_enum_p.all;
entity changes is port (s : in state; n : out integer := 0); end;
architecture a of changes is
  signal c : integer := 0;
begin
  process (s) begin if s'event then c <= c + 1; end if; end process;
  n <= c;
end;

use work.types_enum_p.all;
entity enumwrite is end;
architecture t of enumwrite is
  signal s : state := idle;
begin
  reader : process begin wait on s; report "reader woke with " & state'image(s); wait; end process;
  process begin
    report "at start " & state'image(s);
    s <= shift; report "written " & state'image(s);
    wait for 1 ns; report "after the wait " & state'image(s) & " pos " & integer'image(state'pos(s));
    s <= done; s <= start; report "two writes, still " & state'image(s);
    wait for 0 fs; report "the last holds " & state'image(s);
    wait;
  end process;
end;

use work.types_enum_p.all;
entity enumleft is end;
architecture t of enumleft is
  signal s : state;
  signal t : state;
begin
  reader : process
    variable seen : state;
  begin
    seen := t; wait for 1 ns; report "another process saw " & state'image(seen) & " and now sees " & state'image(t);
    wait;
  end process;
  process
    variable v : state;
  begin
    report "signal " & state'image(s) & " pos " & integer'image(state'pos(s));
    report "variable " & state'image(v);
    t <= done;
    wait for 0 fs; report "after a write " & state'image(t);
    wait;
  end process;
end;

use work.types_enum_p.all;
entity enumorder is end;
architecture t of enumorder is
begin
  process
    variable a : state := start; variable b : state := shift;
  begin
    report "eq " & boolean'image(a = b) & " ne " & boolean'image(a /= b);
    b := start;
    report "eq " & boolean'image(a = b) & " ne " & boolean'image(a /= b);
    wait;
  end process;
end;

use work.types_enum_p.all;
entity enumcase is end;
architecture t of enumcase is
begin
  process
    variable v : state := idle;
    variable n : integer := 0;
  begin
    for i in 0 to 3 loop
      case v is
        when idle => n := 10; v := start;
        when start | shift =>
          n := n + 1;
          if v = start then v := shift; else v := done; end if;
        when others => n := -1;
      end case;
      report "pass " & integer'image(i) & " n " & integer'image(n) & " v " & state'image(v);
    end loop;
    wait;
  end process;
end;

use work.types_enum_p.all;
entity enumport is end;
architecture t of enumport is
  signal s : state := idle; signal n : state := idle;
begin
  u : entity work.step port map (s => s, n => n);
  process begin
    report "at start n " & state'image(n);
    wait for 0 fs; report "a delta later n " & state'image(n);
    s <= shift;
    wait for 0 fs; report "s " & state'image(s) & " n " & state'image(n);
    wait for 0 fs; report "s " & state'image(s) & " n " & state'image(n);
    s <= done;
    wait for 1 ns; report "s " & state'image(s) & " n " & state'image(n);
    wait;
  end process;
end;

use work.types_enum_p.all;
entity enumregister is end;
architecture t of enumregister is
  signal clk : bit := '0'; signal go : bit := '0'; signal s : state := idle;
begin
  u : entity work.fsm port map (clk => clk, go => go, s => s);
  process begin
    clk <= '1'; wait for 1 ns; report "no go: " & state'image(s);
    clk <= '0'; go <= '1'; wait for 1 ns;
    clk <= '1'; wait for 0 fs; report "at the edge " & state'image(s);
    wait for 0 fs; report "a delta later " & state'image(s);
    wait for 0 fs; report "two later " & state'image(s);
    wait for 1 ns; clk <= '0'; wait for 1 ns;
    for i in 0 to 3 loop
      clk <= '1'; wait for 1 ns; report "edge " & integer'image(i) & " gives " & state'image(s);
      clk <= '0'; wait for 1 ns;
    end loop;
    wait;
  end process;
end;

use work.types_enum_p.all;
entity enumevent is end;
architecture t of enumevent is
  signal s : state := start;
  signal n : integer := 0;
begin
  u : entity work.changes port map (s => s, n => n);
  process begin
    wait for 1 ns; s <= start;
    wait for 1 ns; report "same value: " & integer'image(n) & " events";
    s <= shift;
    wait for 1 ns; report "new value: " & integer'image(n) & " events, was " & state'image(s'last_value);
    s <= done; s <= shift;
    wait for 1 ns; report "away and back in one delta: " & integer'image(n) & " events";
    wait;
  end process;
end;

use work.types_enum_p.all;
entity enumcall is end;
architecture t of enumcall is
  signal s : state := shift; signal y : state := idle;
begin
  y <= after_it(s);
  process begin
    wait for 0 fs; report "concurrent call " & state'image(y);
    s <= after_it(after_it(s)); report "s still " & state'image(s);
    wait for 0 fs; report "s " & state'image(s) & " y " & state'image(y);
    wait for 0 fs; report "s " & state'image(s) & " y " & state'image(y);
    wait;
  end process;
end;

use work.types_enum_p.all;
entity enumparts is end;
architecture t of enumparts is
  signal c : cell; signal cs : states;
begin
  reader : process
    variable s : state; variable b : bit; variable e : state;
  begin
    s := c.s; b := c.b; e := cs(2);
    wait for 1 ns; report "another process saw " & state'image(s) & " " & bit'image(b) & " " & state'image(e) & " and now sees " & state'image(c.s) & " " & state'image(cs(1));
    wait;
  end process;
  process begin
    report "field " & state'image(c.s) & " " & bit'image(c.b) & " elements " & state'image(cs(0)) & " " & state'image(cs(1)) & " " & state'image(cs(2));
    cs(1) <= done; c.s <= shift;
    wait for 0 fs; report "written " & state'image(c.s) & " " & bit'image(c.b) & " elements " & state'image(cs(0)) & " " & state'image(cs(1)) & " " & state'image(cs(2));
    wait;
  end process;
end;

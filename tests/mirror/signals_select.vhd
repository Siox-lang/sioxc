-- Conditional and selected concurrent assignments (`when ... else`, `with ... select`, and
-- a case statement in a process): which inputs wake them, how many delta cycles they take,
-- what they give at time zero, and the same with a register before or behind the choice.
package signals_select_p is type mode is (idle, run, stop); end;

entity events is port (x : in integer; n : out integer := 0); end;
architecture x of events is begin
  process (x) begin if x'event then n <= n + 1; end if; end process;
end;

entity mux is port (s : in bit; a : in integer; b : in integer; y : out integer := 0); end;
architecture x of mux is begin y <= a when s = '1' else b; end;

entity conditional is end;
architecture t of conditional is
  signal s : bit := '0'; signal a : integer := 1; signal b : integer := 2;
  signal y : integer := 0; signal n : integer := 0;
begin
  u : entity work.mux port map (s => s, a => a, b => b, y => y);
  e : entity work.events port map (x => y, n => n);
  process begin
    report "start y " & integer'image(y);
    wait for 0 fs; report "delta 1 y " & integer'image(y);
    wait for 1 ns; report "settled y " & integer'image(y) & " events " & integer'image(n);
    s <= '1';
    wait for 0 fs; report "select, delta 1 y " & integer'image(y);
    wait for 0 fs; report "select, delta 2 y " & integer'image(y);
    wait for 1 ns; b <= 20;
    wait for 1 ns; report "the other input y " & integer'image(y) & " events " & integer'image(n);
    a <= 10;
    wait for 1 ns; report "the chosen input y " & integer'image(y) & " events " & integer'image(n);
    s <= '0'; a <= 11; b <= 21;
    wait for 1 ns; report "all three at once y " & integer'image(y) & " events " & integer'image(n);
    wait;
  end process;
end;

entity clamp is port (x : in integer; y : out integer := 0); end;
architecture a of clamp is begin y <= 200 when x > 200 else 10 when x < 10 else x; end;

entity firstthatholds is end;
architecture t of firstthatholds is
  signal x : integer := 0; signal y : integer := 0;
begin
  u : entity work.clamp port map (x => x, y => y);
  process begin
    report "start y " & integer'image(y);
    wait for 0 fs; report "delta 1 y " & integer'image(y);
    x <= 50; wait for 1 ns; report "x 50 y " & integer'image(y);
    x <= 500; wait for 1 ns; report "x 500 y " & integer'image(y);
    x <= 200; wait for 1 ns; report "x 200 y " & integer'image(y);
    x <= 10; wait for 0 fs; wait for 0 fs; report "x 10, delta 2 y " & integer'image(y);
    x <= 9; wait for 0 fs; wait for 0 fs; report "x 9, delta 2 y " & integer'image(y);
    wait;
  end process;
end;

use work.signals_select_p.all;
entity pick is port (s : in mode; a : in integer; b : in integer; y : out integer := 0); end;
architecture x of pick is begin
  with s select y <= a when idle, b when run, 0 - 1 when stop;
end;

use work.signals_select_p.all;
entity selectedbyenum is end;
architecture t of selectedbyenum is
  signal s : mode := run; signal a : integer := 1; signal b : integer := 2;
  signal y : integer := 0; signal n : integer := 0;
begin
  u : entity work.pick port map (s => s, a => a, b => b, y => y);
  e : entity work.events port map (x => y, n => n);
  process begin
    report "start y " & integer'image(y);
    wait for 0 fs; report "delta 1 y " & integer'image(y);
    wait for 1 ns; s <= idle;
    wait for 0 fs; report "idle, delta 1 y " & integer'image(y);
    wait for 0 fs; report "idle, delta 2 y " & integer'image(y);
    wait for 1 ns; s <= stop; a <= 5;
    wait for 1 ns; report "stop y " & integer'image(y) & " events " & integer'image(n);
    a <= 6; b <= 7;
    wait for 1 ns; report "inputs while stopped y " & integer'image(y) & " events " & integer'image(n);
    s <= run;
    wait for 1 ns; report "run y " & integer'image(y) & " events " & integer'image(n);
    wait;
  end process;
end;

entity table is port (i : in integer; y : out integer := 0); end;
architecture x of table is begin
  with i select y <= 11 when 0, 22 when 1, 33 when 2, 99 when others;
end;

entity selectedothers is end;
architecture t of selectedothers is
  signal i : integer := 2; signal y : integer := 0;
begin
  u : entity work.table port map (i => i, y => y);
  process begin
    report "start y " & integer'image(y);
    wait for 0 fs; report "delta 1 y " & integer'image(y);
    i <= 0; wait for 1 ns; report "i 0 y " & integer'image(y);
    i <= 1; wait for 1 ns; report "i 1 y " & integer'image(y);
    i <= 7; wait for 1 ns; report "i 7 y " & integer'image(y);
    i <= 0 - 1; wait for 1 ns; report "i -1 y " & integer'image(y);
    wait;
  end process;
end;

use work.signals_select_p.all;
entity keep is port (s : in mode; a : in integer; y : out integer := 0); end;
architecture x of keep is begin
  process (s, a) begin
    case s is
      when idle => y <= 0;
      when run => y <= a;
      when stop => null;
    end case;
  end process;
end;

use work.signals_select_p.all;
entity caseholds is end;
architecture t of caseholds is
  signal s : mode := idle; signal a : integer := 3; signal y : integer := 0;
begin
  u : entity work.keep port map (s => s, a => a, y => y);
  process begin
    wait for 1 ns; report "idle y " & integer'image(y);
    s <= run; wait for 0 fs; report "run, delta 1 y " & integer'image(y);
    wait for 0 fs; report "run, delta 2 y " & integer'image(y);
    a <= 4; wait for 1 ns; report "run, a changed y " & integer'image(y);
    s <= stop; a <= 5; wait for 1 ns; report "stop with new a y " & integer'image(y);
    a <= 6; wait for 1 ns; report "stopped y " & integer'image(y);
    s <= idle; wait for 1 ns; report "idle y " & integer'image(y);
    wait;
  end process;
end;

entity muxreg is port (clk : in bit; s : in bit; a : in integer; b : in integer; q : out integer := 0); end;
architecture x of muxreg is
  signal y : integer := 0;
begin
  y <= a when s = '1' else b;
  process (clk) begin if rising_edge(clk) then q <= y; end if; end process;
end;

entity choicethenregister is end;
architecture t of choicethenregister is
  signal clk : bit := '0'; signal s : bit := '0'; signal a : integer := 1; signal b : integer := 2;
  signal q : integer := 0;
begin
  u : entity work.muxreg port map (clk => clk, s => s, a => a, b => b, q => q);
  process begin
    wait for 1 ns; clk <= '1'; s <= '1';
    wait for 0 fs; report "edge with select, delta 1 q " & integer'image(q);
    wait for 0 fs; report "edge with select, delta 2 q " & integer'image(q);
    wait for 1 ns; report "settled q " & integer'image(q);
    clk <= '0'; wait for 1 ns; clk <= '1';
    wait for 1 ns; report "next edge q " & integer'image(q);
    clk <= '0'; a <= 8; wait for 0 fs; clk <= '1';
    wait for 1 ns; report "data a delta before the edge q " & integer'image(q);
    clk <= '0'; wait for 1 ns; clk <= '1';
    wait for 1 ns; report "an edge later q " & integer'image(q);
    wait;
  end process;
end;

entity regmux is port (clk : in bit; d : in bit; a : in integer; b : in integer; y : out integer := 0); end;
architecture x of regmux is
  signal r : bit := '0';
begin
  process (clk) begin if rising_edge(clk) then r <= d; end if; end process;
  y <= a when r = '1' else b;
end;

entity registerthenchoice is end;
architecture t of registerthenchoice is
  signal clk : bit := '0'; signal d : bit := '1'; signal a : integer := 1; signal b : integer := 2;
  signal y : integer := 0;
begin
  u : entity work.regmux port map (clk => clk, d => d, a => a, b => b, y => y);
  process begin
    wait for 1 ns; report "before y " & integer'image(y);
    clk <= '1';
    wait for 0 fs; report "delta 1 y " & integer'image(y);
    wait for 0 fs; report "delta 2 y " & integer'image(y);
    wait for 0 fs; report "delta 3 y " & integer'image(y);
    a <= 5;
    wait for 0 fs; report "a written, delta 1 y " & integer'image(y);
    wait for 0 fs; report "a written, delta 2 y " & integer'image(y);
    wait;
  end process;
end;

entity lateselect is port (s : in bit; a : in integer; b : in integer; y : out integer := 0); end;
architecture x of lateselect is
  signal t : bit := '0';
begin
  t <= s;
  y <= a when t = '1' else b;
end;

entity selectbehinddata is end;
architecture t of selectbehinddata is
  signal s : bit := '0'; signal a : integer := 1; signal b : integer := 2;
  signal y : integer := 0; signal n : integer := 0;
begin
  u : entity work.lateselect port map (s => s, a => a, b => b, y => y);
  e : entity work.events port map (x => y, n => n);
  process begin
    wait for 1 ns; report "before y " & integer'image(y) & " events " & integer'image(n);
    s <= '1'; b <= 30;
    wait for 0 fs; report "delta 1 y " & integer'image(y);
    wait for 0 fs; report "delta 2 y " & integer'image(y);
    wait for 0 fs; report "delta 3 y " & integer'image(y);
    wait for 1 ns; report "settled y " & integer'image(y) & " events " & integer'image(n);
    wait;
  end process;
end;

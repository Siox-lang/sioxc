-- The twin of logic_resolve.siox: the std_logic resolution table through processes and through
-- outputs on one wire, three drivers, a tri-state wire, a pull-up, a driver that holds, a vector.
library ieee; use ieee.std_logic_1164.all;
package logic_resolve_p is
  type vals_t is array (0 to 8) of std_logic;
  constant VALS : vals_t := ('U', 'X', '0', '1', 'Z', 'W', 'L', 'H', '-');
  type arr3 is array (0 to 2) of std_logic;
  type pair is record d : std_logic; v : std_logic; end record;
  function img (s : std_ulogic) return string;
  function row (r : vals_t) return string;
end package;
package body logic_resolve_p is
  function img (s : std_ulogic) return string is begin return std_ulogic'image(s); end;
  function row (r : vals_t) return string is
  begin
    return img(r(0)) & " " & img(r(1)) & " " & img(r(2)) & " " & img(r(3)) & " " & img(r(4)) & " "
      & img(r(5)) & " " & img(r(6)) & " " & img(r(7)) & " " & img(r(8));
  end;
end package body;

library ieee; use ieee.std_logic_1164.all;
entity twoprocesses is port (a, b : in std_logic; w : out std_logic); end;
architecture x of twoprocesses is begin
  one : process (a) begin w <= a; end process;
  two : process (b) begin w <= b; end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity buf is port (a : in std_logic; y : out std_logic); end;
architecture x of buf is begin y <= a; end;

library ieee; use ieee.std_logic_1164.all;
entity threeassignments is port (a, b, c : in std_logic; w : out std_logic); end;
architecture x of threeassignments is begin w <= a; w <= b; w <= c; end;

library ieee; use ieee.std_logic_1164.all;
entity tri is port (d, en : in std_logic; y : out std_logic); end;
architecture x of tri is begin y <= d when en = '1' else 'Z'; end;

library ieee; use ieee.std_logic_1164.all;
entity pulledbus is port (da, ea, db, eb : in std_logic; wire, level : out std_logic); end;
architecture x of pulledbus is
  signal w : std_logic := 'Z';
begin
  ua : entity work.tri port map (d => da, en => ea, y => w);
  ub : entity work.tri port map (d => db, en => eb, y => w);
  w <= 'H';
  wire <= w;
  level <= to_x01(w);
end;

library ieee; use ieee.std_logic_1164.all;
use work.logic_resolve_p.all;
entity arraybuf is port (a : in arr3; y : out arr3); end;
architecture x of arraybuf is begin y <= a; end;

library ieee; use ieee.std_logic_1164.all; use work.logic_resolve_p.all;
entity pairbuf is port (a : in pair; y : out pair); end;
architecture x of pairbuf is begin y <= a; end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity twovectors is port (a, b : in unsigned(3 downto 0); w : out unsigned(3 downto 0)); end;
architecture x of twovectors is begin
  one : process (a) begin w <= a; end process;
  two : process (b) begin w <= b; end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_resolve_p.all;
entity resolvedprocesses is end;
architecture t of resolvedprocesses is
  signal a : std_logic := 'Z'; signal b : std_logic := 'Z'; signal w : std_logic := 'Z';
begin
  u : entity work.twoprocesses port map (a => a, b => b, w => w);
  process
    variable r : vals_t;
  begin
    for k in 0 to 8 loop
      r := ('0', '0', '0', '0', '0', '0', '0', '0', '0');
      a <= VALS(k);
      for j in 0 to 8 loop b <= VALS(j); wait for 1 ns; r(j) := w; end loop;
      report img(a) & " with: " & row(r);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_resolve_p.all;
entity resolvedoutputs is end;
architecture t of resolvedoutputs is
  signal a : std_logic := 'Z'; signal b : std_logic := 'Z'; signal w : std_logic := 'Z';
begin
  u1 : entity work.buf port map (a => a, y => w);
  u2 : entity work.buf port map (a => b, y => w);
  process
    variable r : vals_t;
  begin
    for k in 0 to 8 loop
      r := ('0', '0', '0', '0', '0', '0', '0', '0', '0');
      a <= VALS(k);
      for j in 0 to 8 loop b <= VALS(j); wait for 1 ns; r(j) := w; end loop;
      report img(a) & " with: " & row(r);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_resolve_p.all;
entity threedrivers is end;
architecture t of threedrivers is
  signal a : std_logic := 'Z'; signal b : std_logic := 'H'; signal c : std_logic := 'Z'; signal w : std_logic := 'Z';
begin
  u : entity work.threeassignments port map (a => a, b => b, c => c, w => w);
  process
    variable r : vals_t;
  begin
    for k in 0 to 8 loop
      r := ('0', '0', '0', '0', '0', '0', '0', '0', '0');
      a <= VALS(k);
      for j in 0 to 8 loop c <= VALS(j); wait for 1 ns; r(j) := w; end loop;
      report img(a) & " with 'H' with: " & row(r);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_resolve_p.all;
entity driversatstart is end;
architecture t of driversatstart is
  signal a : std_logic := '1'; signal b : std_logic := 'Z'; signal w : std_logic := 'Z';
begin
  u1 : entity work.buf port map (a => a, y => w);
  u2 : entity work.buf port map (a => b, y => w);
  process begin
    report "at start " & img(w);
    wait for 0 fs; report "a delta later " & img(w);
    wait for 0 fs; report "two later " & img(w);
    b <= '0'; report "written b: " & img(w);
    wait for 0 fs; report "a delta later " & img(w);
    wait for 0 fs; report "two later " & img(w);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_resolve_p.all;
entity tristatebus is end;
architecture t of tristatebus is
  signal da : std_logic := '1'; signal ea : std_logic := '0'; signal db : std_logic := '0'; signal eb : std_logic := '0';
  signal w : std_logic := 'Z';
begin
  ua : entity work.tri port map (d => da, en => ea, y => w);
  ub : entity work.tri port map (d => db, en => eb, y => w);
  process begin
    wait for 1 ns; report "none drives: " & img(w);
    ea <= '1'; wait for 0 fs; report "a enabled, a delta later: " & img(w);
    wait for 0 fs; report "two later: " & img(w);
    wait for 1 ns; eb <= '1'; wait for 1 ns; report "both drive: " & img(w);
    ea <= '0'; wait for 1 ns; report "b alone: " & img(w);
    db <= '1'; ea <= '1'; wait for 1 ns; report "both drive '1': " & img(w);
    ea <= 'X'; eb <= 'H'; wait for 1 ns; report "enables 'X' and 'H': " & img(w);
    da <= 'L'; ea <= '1'; db <= 'W'; eb <= '1'; wait for 1 ns; report "'L' against 'W': " & img(w);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_resolve_p.all;
entity pullup is end;
architecture t of pullup is
  signal da : std_logic := '0'; signal ea : std_logic := '0'; signal db : std_logic := '0'; signal eb : std_logic := '0';
  signal wire : std_logic := 'Z'; signal level : std_logic := 'Z';
begin
  u : entity work.pulledbus port map (da => da, ea => ea, db => db, eb => eb, wire => wire, level => level);
  process begin
    wait for 1 ns; report "released: " & img(wire) & " reads " & img(level);
    ea <= '1'; wait for 1 ns; report "'0' against the pull-up: " & img(wire) & " reads " & img(level);
    da <= '1'; wait for 1 ns; report "'1' with the pull-up: " & img(wire) & " reads " & img(level);
    eb <= '1'; wait for 1 ns; report "'1' against '0': " & img(wire) & " reads " & img(level);
    ea <= '0'; da <= 'L'; db <= 'L'; wait for 1 ns; report "a weak 'L' against it: " & img(wire) & " reads " & img(level);
    eb <= '0'; wait for 0 fs; report "released, a delta later: " & img(wire) & " reads " & img(level);
    wait for 0 fs; report "two later: " & img(wire) & " reads " & img(level);
    wait for 0 fs; report "three later: " & img(wire) & " reads " & img(level);
    wait for 0 fs; report "four later: " & img(wire) & " reads " & img(level);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_resolve_p.all;
entity resolvedvector is end;
architecture t of resolvedvector is
  signal a : unsigned(3 downto 0) := "ZZZZ"; signal b : unsigned(3 downto 0) := "ZZZZ"; signal w : unsigned(3 downto 0) := "ZZZZ";
begin
  u : entity work.twovectors port map (a => a, b => b, w => w);
  process begin
    wait for 1 ns; report "released: " & img(w(3)) & " " & img(w(2)) & " " & img(w(1)) & " " & img(w(0));
    a <= "01ZH"; wait for 1 ns; report "one drives: " & img(w(3)) & " " & img(w(2)) & " " & img(w(1)) & " " & img(w(0));
    b <= "1ZL0"; wait for 1 ns; report "both: " & img(w(3)) & " " & img(w(2)) & " " & img(w(1)) & " " & img(w(0));
    a <= "X-WL"; b <= "U1HH"; wait for 1 ns; report "metavalues: " & img(w(3)) & " " & img(w(2)) & " " & img(w(1)) & " " & img(w(0));
    a(2) <= 'Z'; wait for 0 fs; report "one element, at once: " & img(w(3)) & " " & img(w(2)) & " " & img(w(1)) & " " & img(w(0));
    wait for 0 fs; report "a delta later: " & img(w(3)) & " " & img(w(2)) & " " & img(w(1)) & " " & img(w(0));
    wait for 0 fs; report "two later: " & img(w(3)) & " " & img(w(2)) & " " & img(w(1)) & " " & img(w(0));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_resolve_p.all;
entity arraywire is end;
architecture t of arraywire is
  signal a : arr3 := ('Z', 'Z', 'Z'); signal b : arr3 := ('Z', 'Z', 'Z'); signal w : arr3 := ('Z', 'Z', 'Z');
begin
  u1 : entity work.arraybuf port map (a => a, y => w);
  u2 : entity work.arraybuf port map (a => b, y => w);
  process begin
    report "at start: " & img(w(0)) & " " & img(w(1)) & " " & img(w(2));
    wait for 1 ns; report "released: " & img(w(0)) & " " & img(w(1)) & " " & img(w(2));
    a <= ('0', '1', 'Z'); wait for 1 ns; report "one drives: " & img(w(0)) & " " & img(w(1)) & " " & img(w(2));
    b <= ('1', 'H', 'L'); wait for 1 ns; report "both: " & img(w(0)) & " " & img(w(1)) & " " & img(w(2));
    b(0) <= '-'; a(2) <= 'H'; wait for 1 ns; report "elements written: " & img(w(0)) & " " & img(w(1)) & " " & img(w(2));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_resolve_p.all;
entity recordwire is end;
architecture t of recordwire is
  signal a : pair := (d => 'Z', v => 'Z'); signal b : pair := (d => 'Z', v => 'Z'); signal w : pair := (d => 'Z', v => 'Z');
begin
  u1 : entity work.pairbuf port map (a => a, y => w);
  u2 : entity work.pairbuf port map (a => b, y => w);
  process begin
    report "at start: " & img(w.d) & " " & img(w.v);
    wait for 1 ns; report "released: " & img(w.d) & " " & img(w.v);
    a <= (d => '0', v => '1'); wait for 1 ns; report "one drives: " & img(w.d) & " " & img(w.v);
    b <= (d => '1', v => 'H'); wait for 1 ns; report "both: " & img(w.d) & " " & img(w.v);
    b.d <= 'Z'; a.v <= 'L'; wait for 1 ns; report "fields written: " & img(w.d) & " " & img(w.v);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_resolve_p.all;
entity eventonresolved is end;
architecture t of eventonresolved is
  signal a : std_logic := '0'; signal b : std_logic := 'Z'; signal w : std_logic := 'Z';
begin
  u : entity work.twoprocesses port map (a => a, b => b, w => w);
  watcher : process begin
    for n in 0 to 7 loop
      wait on w for 1 ns;
      report "at " & integer'image(now / 1 fs) & ": w " & img(w) & " event " & boolean'image(w'event);
    end loop;
    wait;
  end process;
  driver : process begin
    wait for 1500 ps; b <= 'L';
    wait for 1 ns; b <= 'H';
    wait for 1 ns; b <= '1';
    wait for 1 ns; b <= 'X';
    wait for 1 ns; a <= '1';
    wait;
  end process;
end;

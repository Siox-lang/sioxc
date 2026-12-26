-- The twin of logic_edges.siox: rising_edge/falling_edge from and to every value, a register on
-- a weak clock, and what counts as an event on a std_logic.
library ieee; use ieee.std_logic_1164.all;
package logic_edges_p is
  type vals_t is array (0 to 8) of std_logic;
  constant VALS : vals_t := ('U', 'X', '0', '1', 'Z', 'W', 'L', 'H', '-');
  type ints_t is array (0 to 8) of integer;
  function img (s : std_ulogic) return string;
  function img (b : boolean) return string;
  function img (i : integer) return string;
end package;
package body logic_edges_p is
  function img (s : std_ulogic) return string is begin return std_ulogic'image(s); end;
  function img (b : boolean) return string is begin return boolean'image(b); end;
  function img (i : integer) return string is begin return integer'image(i); end;
end package body;

library ieee; use ieee.std_logic_1164.all;
entity edgecount is port (s : in std_logic; r, f, e : out integer := 0); end;
architecture a of edgecount is
  signal rc : integer := 0; signal fc : integer := 0; signal ec : integer := 0;
begin
  process (s) begin
    if rising_edge(s) then rc <= rc + 1; end if;
    if falling_edge(s) then fc <= fc + 1; end if;
    if s'event then ec <= ec + 1; end if;
  end process;
  r <= rc; f <= fc; e <= ec;
end;

library ieee; use ieee.std_logic_1164.all;
entity reg is port (clk, d : in std_logic; q : out std_logic); end;
architecture a of reg is
  signal r : std_logic := '0';
begin
  process (clk) begin if rising_edge(clk) then r <= d; end if; end process;
  q <= r;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_edges_p.all;
entity edgetable is end;
architecture t of edgetable is
  signal s : std_logic := 'U'; signal r : integer := 0; signal f : integer := 0; signal e : integer := 0;
begin
  u : entity work.edgecount port map (s => s, r => r, f => f, e => e);
  process
    variable c : ints_t;
    variable r0, f0, e0 : integer;
  begin
    for k in 0 to 8 loop
      c := (0, 0, 0, 0, 0, 0, 0, 0, 0);
      for j in 0 to 8 loop
        s <= VALS(k); wait for 1 ns;
        r0 := r; f0 := f; e0 := e;
        s <= VALS(j); wait for 1 ns;
        c(j) := (e - e0) + (r - r0) + 2 * (f - f0);
      end loop;
      report "from " & img(VALS(k)) & ": " & img(c(0)) & " " & img(c(1)) & " " & img(c(2)) & " " & img(c(3)) & " "
        & img(c(4)) & " " & img(c(5)) & " " & img(c(6)) & " " & img(c(7)) & " " & img(c(8));
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_edges_p.all;
entity edgeseen is end;
architecture t of edgeseen is
  signal clk : std_logic := '0';
begin
  watcher : process begin
    for n in 0 to 9 loop
      wait on clk;
      report img(clk'last_value) & " to " & img(clk) & ": rising " & img(rising_edge(clk)) & " falling " & img(falling_edge(clk)) & " edge " & img(clk'event);
      if n = 0 then wait for 0 fs; report "a delta later: rising " & img(rising_edge(clk)) & " event " & img(clk'event); end if;
    end loop;
    wait;
  end process;
  driver : process begin
    wait for 1 ns; clk <= '1';
    wait for 1 ns; clk <= 'L';
    wait for 1 ns; clk <= 'H';
    wait for 1 ns; clk <= 'X';
    wait for 1 ns; clk <= '1';
    wait for 1 ns; clk <= 'Z';
    wait for 1 ns; clk <= '0';
    wait for 1 ns; clk <= 'W';
    wait for 1 ns; clk <= 'H';
    wait for 1 ns; clk <= '0';
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_edges_p.all;
entity waitforedge is end;
architecture t of waitforedge is
  signal clk : std_logic := 'U';
begin
  waiter : process begin
    wait until rising_edge(clk); report "rising at " & img(now / 1 fs) & " clk " & img(clk) & " old " & img(clk'last_value);
    wait until falling_edge(clk); report "falling at " & img(now / 1 fs) & " clk " & img(clk) & " old " & img(clk'last_value);
    wait;
  end process;
  driver : process begin
    wait for 1 ns; clk <= '0';
    wait for 1 ns; clk <= 'X';
    wait for 1 ns; clk <= '1';
    wait for 1 ns; clk <= 'L';
    wait for 1 ns; clk <= 'H';
    wait for 1 ns; clk <= 'Z';
    wait for 1 ns; clk <= '0';
    wait for 1 ns; clk <= '1';
    wait for 1 ns; clk <= 'L';
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_edges_p.all;
entity weakclock is end;
architecture t of weakclock is
  signal clk : std_logic := 'U'; signal d : std_logic := '1'; signal q : std_logic := '0';
begin
  u : entity work.reg port map (clk => clk, d => d, q => q);
  process begin
    report "at start q " & img(q);
    clk <= '1'; wait for 1 ns; report "U to 1: q " & img(q);
    clk <= 'L'; wait for 1 ns; report "1 to L: q " & img(q);
    clk <= 'H'; wait for 0 fs; report "L to H, a delta later: q " & img(q);
    wait for 0 fs; report "two later: q " & img(q);
    wait for 0 fs; report "three later: q " & img(q);
    wait for 1 ns; d <= 'Z'; clk <= 'X'; wait for 1 ns; report "H to X: q " & img(q);
    clk <= '1'; wait for 1 ns; report "X to 1: q " & img(q);
    clk <= '0'; wait for 1 ns; clk <= 'H'; wait for 1 ns; report "0 to H: q " & img(q);
    d <= '-'; clk <= 'L'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "L to 1: q " & img(q);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_edges_p.all;
entity edgeatstart is end;
architecture t of edgeatstart is
  signal high : std_logic := '1'; signal low : std_logic := '0'; signal raised : std_logic := '0';
  signal r1 : integer := 0; signal f1 : integer := 0; signal e1 : integer := 0;
  signal r2 : integer := 0; signal f2 : integer := 0; signal e2 : integer := 0;
begin
  u1 : entity work.edgecount port map (s => high, r => r1, f => f1, e => e1);
  u2 : entity work.edgecount port map (s => raised, r => r2, f => f2, e => e2);
  raised <= not low;
  process begin
    report "at start: declared high " & img(r1) & " " & img(e1) & " raised " & img(raised) & " " & img(r2) & " " & img(e2);
    wait for 0 fs; report "a delta later: " & img(r1) & " " & img(e1) & " raised " & img(raised) & " " & img(r2) & " " & img(e2);
    wait for 0 fs; report "two later: " & img(r1) & " " & img(e1) & " raised " & img(raised) & " " & img(r2) & " " & img(e2);
    wait for 0 fs; report "three later: " & img(r1) & " " & img(e1) & " raised " & img(raised) & " " & img(r2) & " " & img(e2);
    wait for 1 ns; report "at 1ns: " & img(r1) & " " & img(f1) & " " & img(e1) & " raised " & img(r2) & " " & img(f2) & " " & img(e2);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_edges_p.all;
entity eventonstrength is end;
architecture t of eventonstrength is
  signal s : std_logic := '0';
begin
  watcher : process begin
    for n in 0 to 8 loop
      wait on s for 1 ns;
      report "at " & img(now / 1 fs) & ": s " & img(s) & " event " & img(s'event) & " old " & img(s'last_value);
    end loop;
    wait;
  end process;
  driver : process begin
    s <= 'L';
    wait for 1 ns; s <= 'L';
    wait for 1 ns; s <= 'X';
    wait for 1 ns; s <= 'X';
    wait for 1 ns; s <= 'U';
    wait for 1 ns; s <= '-';
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_edges_p.all;
entity eventonvector is end;
architecture t of eventonvector is
  signal v : unsigned(3 downto 0) := "0101";
begin
  watcher : process begin
    for n in 0 to 6 loop
      wait on v for 1 ns;
      report "at " & img(now / 1 fs) & ": v " & img(v(3)) & " " & img(v(2)) & " " & img(v(1)) & " " & img(v(0)) & " event " & img(v'event);
    end loop;
    wait;
  end process;
  driver : process begin
    v(0) <= 'H';
    wait for 1 ns; v <= "010H";
    wait for 1 ns; v(3) <= 'Z';
    wait for 1 ns; v(3) <= 'Z';
    wait for 1 ns; v <= "X10H";
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_edges_p.all;
entity waitforone is end;
architecture t of waitforone is
  signal s : std_logic := 'U';
begin
  waiter : process begin
    wait until s = '1'; report "woken at " & img(now / 1 fs) & " with " & img(s);
    wait until s /= '1' for 10 ns; report "then at " & img(now / 1 fs) & " with " & img(s);
    wait;
  end process;
  driver : process begin
    wait for 1 ns; s <= 'H';
    wait for 1 ns; s <= 'X';
    wait for 1 ns; s <= '1';
    wait for 1 ns; s <= '1';
    wait for 1 ns; s <= 'H';
    wait;
  end process;
end;

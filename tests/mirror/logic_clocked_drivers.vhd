-- The twin of logic_clocked_drivers.siox: clocked drivers of a resolved signal.
library ieee; use ieee.std_logic_1164.all;
entity tworegisters is port (clk, a, b : in std_logic; w : out std_logic); end;
architecture x of tworegisters is begin
  one : process (clk) begin if rising_edge(clk) then w <= a; end if; end process;
  two : process (clk) begin if rising_edge(clk) then w <= b; end if; end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity mixed is port (clk : in bit; a : in std_logic; b : in std_logic; y : out std_logic); end;
architecture a of mixed is begin
  process (clk) begin if clk'event and clk = '1' then y <= a; end if; end process;
  y <= b;
end;

library ieee; use ieee.std_logic_1164.all;
entity registeredbus is port (clk, da, ea, db, eb : in std_logic; y : out std_logic); end;
architecture x of registeredbus is
  signal bus_s : std_logic := 'Z';
begin
  pa : process (clk) begin if rising_edge(clk) then if ea = '1' then bus_s <= da; else bus_s <= 'Z'; end if; end if; end process;
  pb : process (clk) begin if rising_edge(clk) then if eb = '1' then bus_s <= db; else bus_s <= 'Z'; end if; end if; end process;
  y <= bus_s;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity registeredhalves is port (clk : in std_logic; a, b : in unsigned(2 downto 0); y3, y2, y1, y0 : out std_logic); end;
architecture x of registeredhalves is
  signal v : unsigned(3 downto 0) := "ZZZZ";
begin
  upper : process (clk) begin if rising_edge(clk) then v(3 downto 1) <= a; end if; end process;
  lower : process (clk) begin if rising_edge(clk) then v(2 downto 0) <= b; end if; end process;
  y3 <= v(3); y2 <= v(2); y1 <= v(1); y0 <= v(0);
end;

library ieee; use ieee.std_logic_1164.all;
entity clockeddrivers is end;
architecture t of clockeddrivers is
  signal clk : std_logic := '0'; signal a : std_logic := '1'; signal b : std_logic := 'Z'; signal w : std_logic := 'Z';
begin
  u : entity work.tworegisters port map (clk => clk, a => a, b => b, w => w);
  process begin
    wait for 1 ns; report "before a clock: " & std_logic'image(w);
    clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns; report "first edge: " & std_logic'image(w);
    b <= '0'; clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns; report "both drive: " & std_logic'image(w);
    a <= 'Z'; clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns; report "b alone: " & std_logic'image(w);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity processandassign is end;
architecture t of processandassign is
  signal clk : bit := '0'; signal a : std_logic := '1'; signal b : std_logic := 'Z'; signal y : std_logic := 'U';
begin
  u : entity work.mixed port map (clk => clk, a => a, b => b, y => y);
  process begin
    report "start " & std_logic'image(y);
    wait for 0 fs; report "d1 " & std_logic'image(y);
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "clocked 1, Z: " & std_logic'image(y);
    b <= '0'; wait for 0 fs; wait for 0 fs; report "clocked 1, 0: " & std_logic'image(y);
    b <= '1'; wait for 0 fs; wait for 0 fs; report "clocked 1, 1: " & std_logic'image(y);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity registeredtristate is end;
architecture t of registeredtristate is
  signal clk : std_logic := '0'; signal da : std_logic := '1'; signal ea : std_logic := '1';
  signal db : std_logic := '0'; signal eb : std_logic := '0'; signal y : std_logic := 'Z';
begin
  u : entity work.registeredbus port map (clk => clk, da => da, ea => ea, db => db, eb => eb, y => y);
  process begin
    wait for 1 ns; report "before a clock: " & std_logic'image(y);
    clk <= '1'; wait for 0 fs; report "a delta after the edge: " & std_logic'image(y);
    wait for 0 fs; report "two: " & std_logic'image(y);
    wait for 0 fs; report "three: " & std_logic'image(y);
    wait for 1 ns; clk <= '0'; eb <= '1'; wait for 1 ns; report "enabled between the edges: " & std_logic'image(y);
    clk <= '1'; wait for 1 ns; report "both drive: " & std_logic'image(y);
    clk <= '0'; ea <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "b alone: " & std_logic'image(y);
    clk <= '0'; eb <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "none: " & std_logic'image(y);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity clockedelements is end;
architecture t of clockedelements is
  signal clk : std_logic := '0'; signal a : unsigned(2 downto 0) := "101"; signal b : unsigned(2 downto 0) := "ZZ0";
  signal y3, y2, y1, y0 : std_logic;
begin
  u : entity work.registeredhalves port map (clk => clk, a => a, b => b, y3 => y3, y2 => y2, y1 => y1, y0 => y0);
  process begin
    wait for 1 ns; report "before a clock: " & std_logic'image(y3) & " " & std_logic'image(y2) & " " & std_logic'image(y1) & " " & std_logic'image(y0);
    clk <= '1'; wait for 1 ns; report "first edge: " & std_logic'image(y3) & " " & std_logic'image(y2) & " " & std_logic'image(y1) & " " & std_logic'image(y0);
    clk <= '0'; b <= "110"; wait for 1 ns; report "between the edges: " & std_logic'image(y3) & " " & std_logic'image(y2) & " " & std_logic'image(y1) & " " & std_logic'image(y0);
    clk <= '1'; wait for 1 ns; report "second edge: " & std_logic'image(y3) & " " & std_logic'image(y2) & " " & std_logic'image(y1) & " " & std_logic'image(y0);
    wait;
  end process;
end;

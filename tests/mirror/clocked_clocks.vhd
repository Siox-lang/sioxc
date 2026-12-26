-- Clocks that are not a plain input: a gated clock (`clk and en`), an
-- inverted one, a selected one; and std_logic clocks with `rising_edge` of
-- std_logic_1164: weak levels count, unknown ones do not.
entity gated is port (clk : in bit; en : in bit; d : in integer; q : out integer := 0; g : out bit := '0'); end;
architecture a of gated is
  signal gclk : bit := '0'; signal r : integer := 0;
begin
  gclk <= clk and en;
  process (gclk) begin if gclk'event and gclk = '1' then r <= d; end if; end process;
  q <= r; g <= gclk;
end;

entity gatedbyregister is port (clk : in bit; stop : in bit; d : in integer; q : out integer := 0); end;
architecture a of gatedbyregister is
  signal en : bit := '1'; signal gclk : bit := '0'; signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then if stop = '1' then en <= '0'; end if; end if; end process;
  gclk <= clk and en;
  process (gclk) begin if gclk'event and gclk = '1' then r <= d; end if; end process;
  q <= r;
end;

entity inverted is port (clk : in bit; d : in integer; q1 : out integer := 0; q2 : out integer := 0); end;
architecture a of inverted is
  signal nclk : bit := '0'; signal r1 : integer := 0; signal r2 : integer := 0;
begin
  nclk <= not clk;
  process (clk) begin if clk'event and clk = '0' then r1 <= d; end if; end process;
  process (nclk) begin if nclk'event and nclk = '1' then r2 <= r1 + 100; end if; end process;
  q1 <= r1; q2 <= r2;
end;

entity startedge is port (clk : in bit; n : out integer := 0); end;
architecture a of startedge is
  signal nclk : bit := '0'; signal r : integer := 0;
begin
  nclk <= not clk;
  process (nclk) begin if nclk'event and nclk = '1' then r <= r + 1; end if; end process;
  n <= r;
end;

entity selected is port (a : in bit; b : in bit; sel : in bit; n : out integer := 0); end;
architecture a of selected is
  signal mclk : bit := '0'; signal r : integer := 0;
begin
  mclk <= b when sel = '1' else a;
  process (mclk) begin if mclk'event and mclk = '1' then r <= r + 1; end if; end process;
  n <= r;
end;

library ieee; use ieee.std_logic_1164.all;
entity edges is port (clk : in std_logic; up : out integer := 0; down : out integer := 0); end;
architecture a of edges is
  signal u : integer := 0; signal d : integer := 0;
begin
  process (clk) begin if rising_edge(clk) then u <= u + 1; end if; end process;
  process (clk) begin if falling_edge(clk) then d <= d + 1; end if; end process;
  up <= u; down <= d;
end;

library ieee; use ieee.std_logic_1164.all;
entity levels is port (clk : in std_logic; edge : out integer := 0; level : out integer := 0); end;
architecture a of levels is
  signal e : integer := 0; signal l : integer := 0;
begin
  process (clk) begin if rising_edge(clk) then e <= e + 1; end if; end process;
  process (clk) begin if clk'event and clk = '1' then l <= l + 1; end if; end process;
  edge <= e; level <= l;
end;

library ieee; use ieee.std_logic_1164.all;
entity gatedlogic is port (clk : in std_logic; en : in std_logic; g : out std_logic := '0'; n : out integer := 0); end;
architecture a of gatedlogic is
  signal gclk : std_logic := '0'; signal r : integer := 0;
begin
  gclk <= clk and en;
  process (gclk) begin if rising_edge(gclk) then r <= r + 1; end if; end process;
  g <= gclk; n <= r;
end;

entity gatedbehind is end;
architecture t of gatedbehind is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : integer := 5; signal q : integer := 0; signal g : bit := '0';
begin
  u : entity work.gated port map (clk => clk, en => en, d => d, q => q, g => g);
  process begin
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "at the edge g " & bit'image(g) & " q " & integer'image(q);
    wait for 0 fs; report "one delta later g " & bit'image(g) & " q " & integer'image(q);
    wait for 0 fs; report "two deltas later g " & bit'image(g) & " q " & integer'image(q);
    wait for 0 fs; report "three deltas later g " & bit'image(g) & " q " & integer'image(q);
    wait for 0 fs; report "four deltas later g " & bit'image(g) & " q " & integer'image(q);
    wait;
  end process;
end;

entity gatemoves is end;
architecture t of gatemoves is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : integer := 5; signal q : integer := 0; signal g : bit := '0';
begin
  u : entity work.gated port map (clk => clk, en => en, d => d, q => q, g => g);
  process begin
    wait for 1 ns; en <= '0'; clk <= '1'; wait for 1 ns; report "dropped with the edge g " & bit'image(g) & " q " & integer'image(q);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "closed g " & bit'image(g) & " q " & integer'image(q);
    en <= '1'; wait for 1 ns; report "opened, clock high g " & bit'image(g) & " q " & integer'image(q);
    d <= 6; en <= '0'; wait for 1 ns; en <= '1'; wait for 1 ns; report "opened again g " & bit'image(g) & " q " & integer'image(q);
    d <= 7; clk <= '0'; wait for 1 ns; report "clock low g " & bit'image(g) & " q " & integer'image(q);
    en <= '0'; wait for 1 ns; en <= '1'; clk <= '1'; wait for 1 ns; report "raised with the edge g " & bit'image(g) & " q " & integer'image(q);
    wait;
  end process;
end;

entity gateglitch is end;
architecture t of gateglitch is
  signal clk : bit := '0'; signal stop : bit := '0'; signal d : integer := 5; signal q : integer := 0;
begin
  u : entity work.gatedbyregister port map (clk => clk, stop => stop, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 1, open q " & integer'image(q);
    clk <= '0'; d <= 6; stop <= '1'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 2, closing q " & integer'image(q);
    clk <= '0'; d <= 7; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 3, closed q " & integer'image(q);
    wait;
  end process;
end;

entity invertedclock is end;
architecture t of invertedclock is
  signal clk : bit := '1'; signal d : integer := 5; signal q1 : integer := 0; signal q2 : integer := 0;
begin
  u : entity work.inverted port map (clk => clk, d => d, q1 => q1, q2 => q2);
  process begin
    wait for 1 ns; report "clock high q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    clk <= '0';
    wait for 0 fs; wait for 0 fs; report "one delta after the fall q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    wait for 0 fs; report "two deltas q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    wait for 0 fs; report "three deltas q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    wait for 1 ns; d <= 6; clk <= '1'; wait for 1 ns; report "clock high q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    clk <= '0'; wait for 1 ns; report "clock low q1 " & integer'image(q1) & " q2 " & integer'image(q2);
    wait;
  end process;
end;

entity edgeatstart is end;
architecture t of edgeatstart is
  signal clk : bit := '0'; signal n : integer := 0;
begin
  u : entity work.startedge port map (clk => clk, n => n);
  process begin
    report "at start n " & integer'image(n);
    wait for 0 fs; report "one delta in n " & integer'image(n);
    wait for 0 fs; report "two deltas in n " & integer'image(n);
    wait for 0 fs; report "three deltas in n " & integer'image(n);
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "clock high n " & integer'image(n);
    clk <= '0'; wait for 1 ns; report "clock low n " & integer'image(n);
    wait;
  end process;
end;

entity selectedclock is end;
architecture t of selectedclock is
  signal a : bit := '0'; signal b : bit := '1'; signal sel : bit := '0'; signal n : integer := 0;
begin
  u : entity work.selected port map (a => a, b => b, sel => sel, n => n);
  process begin
    wait for 1 ns; report "on a, low n " & integer'image(n);
    sel <= '1'; wait for 1 ns; report "to b, high n " & integer'image(n);
    sel <= '0'; wait for 1 ns; report "back to a n " & integer'image(n);
    a <= '1'; wait for 1 ns; report "a rises n " & integer'image(n);
    sel <= '1'; wait for 1 ns; report "to b, both high n " & integer'image(n);
    a <= '0'; b <= '0'; sel <= '0'; wait for 1 ns; a <= '1'; sel <= '1'; b <= '1'; wait for 1 ns; report "all at once n " & integer'image(n);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity unknownlevels is end;
architecture t of unknownlevels is
  signal clk : std_logic := 'U'; signal up : integer := 0; signal down : integer := 0;
  impure function img return string is begin return "up " & integer'image(up) & " down " & integer'image(down); end;
begin
  u : entity work.edges port map (clk => clk, up => up, down => down);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "U to 1: " & img;
    clk <= '0'; wait for 1 ns; report "1 to 0: " & img;
    clk <= '1'; wait for 1 ns; report "0 to 1: " & img;
    clk <= 'X'; wait for 1 ns; report "1 to X: " & img;
    clk <= '0'; wait for 1 ns; report "X to 0: " & img;
    clk <= 'X'; wait for 1 ns; report "0 to X: " & img;
    clk <= '1'; wait for 1 ns; report "X to 1: " & img;
    clk <= 'Z'; wait for 1 ns; clk <= '0'; wait for 1 ns; report "1 to Z to 0: " & img;
    clk <= '-'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "0 to - to 1: " & img;
    clk <= 'W'; wait for 1 ns; clk <= '0'; wait for 1 ns; report "1 to W to 0: " & img;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity weaklevels is end;
architecture t of weaklevels is
  signal clk : std_logic := '0'; signal up : integer := 0; signal down : integer := 0;
  impure function img return string is begin return "up " & integer'image(up) & " down " & integer'image(down); end;
begin
  u : entity work.edges port map (clk => clk, up => up, down => down);
  process begin
    wait for 1 ns; clk <= 'H'; wait for 1 ns; report "0 to H: " & img;
    clk <= 'L'; wait for 1 ns; report "H to L: " & img;
    clk <= '1'; wait for 1 ns; report "L to 1: " & img;
    clk <= 'H'; wait for 1 ns; report "1 to H: " & img;
    clk <= '0'; wait for 1 ns; report "H to 0: " & img;
    clk <= 'L'; wait for 1 ns; report "0 to L: " & img;
    clk <= 'H'; wait for 1 ns; report "L to H: " & img;
    clk <= '1'; wait for 1 ns; report "H to 1: " & img;
    clk <= 'L'; wait for 1 ns; report "1 to L: " & img;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity leveltest is end;
architecture t of leveltest is
  signal clk : std_logic := 'U'; signal edge : integer := 0; signal level : integer := 0;
  impure function img return string is begin return "edge " & integer'image(edge) & " level " & integer'image(level); end;
begin
  u : entity work.levels port map (clk => clk, edge => edge, level => level);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "U to 1: " & img;
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "0 to 1: " & img;
    clk <= 'X'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "X to 1: " & img;
    clk <= 'H'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "H to 1: " & img;
    clk <= '0'; wait for 1 ns; clk <= 'H'; wait for 1 ns; report "0 to H: " & img;
    clk <= 'L'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "L to 1: " & img;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity gateunknown is end;
architecture t of gateunknown is
  signal clk : std_logic := '0'; signal en : std_logic := 'U'; signal g : std_logic := '0'; signal n : integer := 0;
  impure function img return string is begin return "g " & std_logic'image(g) & " n " & integer'image(n); end;
begin
  u : entity work.gatedlogic port map (clk => clk, en => en, g => g, n => n);
  process begin
    wait for 1 ns; report "clock low " & img;
    clk <= '1'; wait for 1 ns; report "clock high " & img;
    en <= '1'; wait for 1 ns; report "enable known " & img;
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "next edge " & img;
    clk <= '0'; en <= 'H'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "weak enable " & img;
    clk <= '0'; en <= 'Z'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "floating enable " & img;
    wait;
  end process;
end;

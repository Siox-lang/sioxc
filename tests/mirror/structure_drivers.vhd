-- A signal driven from more than one place. std_logic is resolved: every
-- driver takes part. Parts of an array or of a record may each have their own
-- driver, whatever the type.
package structure_drivers_pkg is
  type pair is record lo : integer; hi : integer; end record;
end;

entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;

library ieee; use ieee.std_logic_1164.all;
entity both is port (a : in std_logic; b : in std_logic; y : out std_logic); end;
architecture a of both is begin y <= a; y <= b; end;

library ieee; use ieee.std_logic_1164.all;
entity tri is port (en : in bit; d : in std_logic; y : out std_logic); end;
architecture a of tri is begin y <= d when en = '1' else 'Z'; end;

library ieee; use ieee.std_logic_1164.all;
entity joined is port (en : in bit; d : in std_logic; b : in std_logic; y : out std_logic); end;
architecture a of joined is begin
  u : entity work.tri port map (en => en, d => d, y => y);
  y <= b;
end;

entity hold is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of hold is begin
  process (clk) begin if clk'event and clk = '1' then q <= d; end if; end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity wide is port (a : in unsigned(3 downto 0); b : in unsigned(3 downto 0); y : out unsigned(3 downto 0)); end;
architecture a of wide is begin y <= a; y <= b; end;

library ieee; use ieee.std_logic_1164.all;
entity idle is port (a : in integer; y : out integer := 0; never : out integer := 0; nobody : out std_logic); end;
architecture a of idle is begin y <= a; end;

library ieee; use ieee.std_logic_1164.all;
entity twoassigns is end;
architecture t of twoassigns is
  signal a : std_logic := '0'; signal b : std_logic := '0'; signal y : std_logic := 'U';
begin
  u : entity work.both port map (a => a, b => b, y => y);
  process begin
    report "start " & std_logic'image(y);
    wait for 0 fs; report "d1 " & std_logic'image(y);
    a <= '1'; wait for 0 fs; report "1 and 0, a delta " & std_logic'image(y);
    wait for 0 fs; report "1 and 0: " & std_logic'image(y);
    b <= 'Z'; wait for 0 fs; wait for 0 fs; report "1 and Z: " & std_logic'image(y);
    a <= 'Z'; wait for 0 fs; wait for 0 fs; report "Z and Z: " & std_logic'image(y);
    b <= 'H'; wait for 0 fs; wait for 0 fs; report "Z and H: " & std_logic'image(y);
    a <= 'L'; wait for 0 fs; wait for 0 fs; report "L and H: " & std_logic'image(y);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity tristate is end;
architecture t of tristate is
  signal e1 : bit := '0'; signal e2 : bit := '0'; signal d1 : std_logic := '1'; signal d2 : std_logic := '0'; signal net : std_logic := 'U';
begin
  u1 : entity work.tri port map (en => e1, d => d1, y => net);
  u2 : entity work.tri port map (en => e2, d => d2, y => net);
  process begin
    report "start " & std_logic'image(net);
    wait for 0 fs; report "nobody " & std_logic'image(net);
    e1 <= '1'; wait for 0 fs; wait for 0 fs; report "first " & std_logic'image(net);
    e1 <= '0'; e2 <= '1'; wait for 0 fs; report "a delta after the swap " & std_logic'image(net);
    wait for 0 fs; report "second " & std_logic'image(net);
    e1 <= '1'; wait for 0 fs; wait for 0 fs; report "both " & std_logic'image(net);
    d2 <= '1'; wait for 0 fs; wait for 0 fs; report "both the same " & std_logic'image(net);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity instanceandassign is end;
architecture t of instanceandassign is
  signal en : bit := '0'; signal d : std_logic := '1'; signal b : std_logic := 'Z'; signal y : std_logic := 'U';
begin
  u : entity work.joined port map (en => en, d => d, b => b, y => y);
  process begin
    wait for 1 ns; report "nobody " & std_logic'image(y);
    b <= '0'; wait for 0 fs; wait for 0 fs; report "the assignment " & std_logic'image(y);
    en <= '1'; wait for 0 fs; wait for 0 fs; report "both " & std_logic'image(y);
    b <= 'Z'; wait for 0 fs; wait for 0 fs; report "the instance " & std_logic'image(y);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity vector is end;
architecture t of vector is
  signal a : unsigned(3 downto 0) := "0011"; signal b : unsigned(3 downto 0) := "0011"; signal y : unsigned(3 downto 0) := "0000";
begin
  u : entity work.wide port map (a => a, b => b, y => y);
  process begin
    wait for 1 ns; report "alike " & std_logic'image(y(3)) & " " & std_logic'image(y(2)) & " " & std_logic'image(y(1)) & " " & std_logic'image(y(0));
    b <= "0101"; wait for 0 fs; wait for 0 fs; report "apart " & std_logic'image(y(3)) & " " & std_logic'image(y(2)) & " " & std_logic'image(y(1)) & " " & std_logic'image(y(0));
    a <= "ZZZZ"; wait for 0 fs; wait for 0 fs; report "one let go " & std_logic'image(y(3)) & " " & std_logic'image(y(2)) & " " & std_logic'image(y(1)) & " " & std_logic'image(y(0));
    wait;
  end process;
end;

entity byelement is end;
architecture t of byelement is
  signal xs : integer_vector(0 to 2) := (1, 0, 0);
begin
  u : entity work.inc port map (a => xs(0), y => xs(1));
  xs(2) <= xs(1) * 10;
  process begin
    wait for 1 ns; report "settled " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    xs(0) <= 5;
    wait for 0 fs; report "w1 " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    wait for 0 fs; report "w2 " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    wait for 0 fs; report "w3 " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    wait;
  end process;
end;

use work.structure_drivers_pkg.all;
entity byfield is end;
architecture t of byfield is
  signal a : integer := 1; signal p : pair := (lo => 0, hi => 0);
begin
  u1 : entity work.inc port map (a => a, y => p.lo);
  u2 : entity work.inc port map (a => p.lo, y => p.hi);
  process begin
    report "start " & integer'image(p.lo) & " " & integer'image(p.hi);
    wait for 0 fs; report "d1 " & integer'image(p.lo) & " " & integer'image(p.hi);
    wait for 0 fs; report "d2 " & integer'image(p.lo) & " " & integer'image(p.hi);
    a <= 7;
    wait for 0 fs; wait for 0 fs; report "w2 " & integer'image(p.lo) & " " & integer'image(p.hi);
    wait for 0 fs; report "w3 " & integer'image(p.lo) & " " & integer'image(p.hi);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity nodriver is end;
architecture t of nodriver is
  signal a : integer := 4; signal y : integer := 0; signal n : integer := 0; signal z : std_logic := 'U';
begin
  u : entity work.idle port map (a => a, y => y, never => n, nobody => z);
  process begin
    report "start " & integer'image(y) & " " & integer'image(n) & " " & std_logic'image(z);
    wait for 1 ns; report "later " & integer'image(y) & " " & integer'image(n) & " " & std_logic'image(z);
    wait;
  end process;
end;

entity driverstart is end;
architecture t of driverstart is
  signal clk : bit := '0'; signal d : integer := 5; signal q : integer := 77;
begin
  u : entity work.hold port map (clk => clk, d => d, q => q);
  process begin
    report "start " & integer'image(q);
    wait for 1 ns; report "later " & integer'image(q);
    clk <= '1'; wait for 1 ns; report "clocked " & integer'image(q);
    wait;
  end process;
end;

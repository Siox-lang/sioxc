-- What `tests/vhpi/probe.siox` is in Siox: `probe.c` finds the same in both.
library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;

package types is
  type Mode is (Idle, Load, Run);
  type Bus_t is record
    valid : std_logic;
    data : std_logic_vector(3 downto 0);
  end record;
  type Memory_t is array (0 to 3) of unsigned(7 downto 0);
  type Row_t is array (0 to 1) of unsigned(2 downto 0);
  type Table_t is array (0 to 1) of Row_t;
  type Buses_t is array (0 to 1) of Bus_t;
  type Modes_t is array (0 to 1) of Mode;
  subtype Digit_t is integer range 0 to 9;
  type Numbers_t is array (0 to 2) of Digit_t;
end package;

library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;

entity Stage is
  port (clk : in std_logic; d : in unsigned(7 downto 0); q : out unsigned(7 downto 0));
end entity;

architecture rtl of Stage is
  signal held : unsigned(7 downto 0) := (others => '0');
begin
  process (clk) begin
    if rising_edge(clk) then held <= d; end if;
  end process;
  q <= held;
end architecture;

library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;
use work.types.all;

entity Probe is
  port (
    clk : in std_logic; d : in unsigned(7 downto 0); wide : in signed(69 downto 0);
    up : in std_logic_vector(0 to 3); level : in real := 0.0; count : in integer := 0;
    digit : in integer range 0 to 9 := 0; enabled : in boolean := false;
    bits : in bit_vector(1 downto 0); link : in Bus_t;
    q : out unsigned(7 downto 0); any : out std_logic);
end entity;

architecture rtl of Probe is
  signal first : unsigned(7 downto 0);
  signal memory : Memory_t;
  signal table : Table_t;
  signal buses : Buses_t;
  signal mode : work.types.Mode := Load;
  signal modes : Modes_t;
  signal numbers : Numbers_t := (others => 0);
begin
  u0 : entity work.Stage port map (clk => clk, d => d, q => first);
  u1 : entity work.Stage port map (clk => clk, d => first, q => q);
  process (clk) begin
    if rising_edge(clk) then
      memory(to_integer(d(1 downto 0))) <= d;
      table(1)(0) <= d(2 downto 0);
      buses(1) <= link;
      modes(0) <= mode;
      numbers(1) <= digit;
    end if;
  end process;
  any <= not link.valid;
end architecture;

-- What `parts.siox` is in Siox: `test_parts.py` passes for both.
library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;

package parts_types is
  type Mode_t is (Idle, Load, Run);
  type Link_t is record
    valid : std_logic;
    data : unsigned(3 downto 0);
  end record;
  type Memory_t is array (0 to 3) of unsigned(3 downto 0);
  type Links_t is array (0 to 1) of Link_t;
end package;

library ieee;
use ieee.std_logic_1164.all;
use work.parts_types.all;

entity Stage is
  port (clk : in std_logic; d : in Link_t; q : out Link_t);
end entity;

architecture rtl of Stage is
  signal held : Link_t;
begin
  process (clk) begin
    if rising_edge(clk) then held <= d; end if;
  end process;
  q <= held;
end architecture;

library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;
use work.parts_types.all;

entity Parts is
  port (
    clk : in std_logic; link : in Link_t; address : in unsigned(1 downto 0); digit : in integer range 0 to 9;
    count : in integer; level : in real; enabled : in boolean; one : in bit; mode : in Mode_t;
    up : in std_logic_vector(0 to 3); out_link : out Link_t; shown : out Mode_t);
end entity;

architecture rtl of Parts is
  signal memory : Memory_t;
  signal links : Links_t;
begin
  stage : entity work.Stage port map (clk => clk, d => link, q => out_link);
  copy_0 : entity work.Stage port map (clk => clk, d => link, q => links(0));
  copy_1 : entity work.Stage port map (clk => clk, d => link, q => links(1));
  process (clk) begin
    if rising_edge(clk) then
      memory(to_integer(address)) <= link.data;
      shown <= mode;
    end if;
  end process;
end architecture;

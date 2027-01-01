library ieee; use ieee.std_logic_1164.all;
use work.enums_types.all;
entity tb is end entity;
architecture t of tb is
  signal clk, go : std_logic := '0';
  signal to_block, from_block, now_in : state;
  signal level_in, level_out : level;
  signal step_in, step_out : step;
begin
  dut : entity work.enums port map (
    clk => clk, state => to_block, request_go => go, request_level => level_in, step => step_in,
    state_o => from_block, level_o => level_out, now => now_in, step_o => step_out);
  process
    procedure tick is begin
      clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns;
    end procedure;
  begin
    wait for 1 ns;
    assert from_block = idle and level_out = low and now_in = idle severity failure;
    for value in state loop
      to_block <= value; wait for 1 ns; assert from_block = value severity failure;
    end loop;
    for value in level loop
      level_in <= value; wait for 1 ns; assert level_out = value severity failure;
    end loop;
    for value in step loop
      step_in <= value; wait for 1 ns; assert step_out = value severity failure;
    end loop;
    level_in <= \Level\; wait for 1 ns; assert level_out = \Level\ severity failure;
    tick; assert now_in = idle severity failure;
    go <= '1'; tick; assert now_in = run severity failure;
    tick; assert now_in = stop severity failure;
    tick; assert now_in = idle severity failure;
    report "all values the same";
    wait;
  end process;
end architecture;

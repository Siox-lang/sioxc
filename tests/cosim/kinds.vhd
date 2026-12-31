library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity tb is end entity;
architecture t of tb is
  signal a, a_o, bus_valid, signal_valid : std_logic;
  signal b, b_o : bit;
  signal c, c_o : std_logic_vector(8 downto 0);
  signal d, d_o : bit_vector(4 downto 0);
  signal u, u_o : unsigned(7 downto 0);
  signal s, s_o : signed(69 downto 0);
  signal i, i_o : integer := 0;
  signal r, r_o : integer range 0 to 9 := 0;
  signal t, t_o : boolean;
  signal x, x_o : real := 0.0;
  signal bus_data, signal_data : std_logic_vector(3 downto 0);
  signal up, up_o : std_logic_vector(0 to 3);
  signal one, one_o : std_logic_vector(0 downto 0);
begin
  dut : entity work.kinds port map (
    a => a, b => b, c => c, d => d, u => u, s => s, i => i, r => r, t => t, x => x,
    bus_valid => bus_valid, bus_data => bus_data, up => up, one => one,
    a_o => a_o, b_o => b_o, c_o => c_o, d_o => d_o, u_o => u_o, s_o => s_o, i_o => i_o,
    r_o => r_o, t_o => t_o, x_o => x_o, signal_valid => signal_valid,
    signal_data => signal_data, up_o => up_o, one_o => one_o);
  process
    procedure check is begin
      wait for 1 ns;
      assert a_o = a and b_o = b and c_o = c and d_o = d and to_string(u_o) = to_string(u)
        and s_o = s and i_o = i and r_o = r and t_o = t and x_o = x and signal_valid = bus_valid
        and signal_data = bus_data and up_o = up and one_o = one severity failure;
    end procedure;
  begin
    a <= '1'; b <= '1'; c <= "UX01ZWLH-"; d <= "10110"; u <= "1010X01Z";
    s <= to_signed(-5, 70); i <= -2147483647 - 1; r <= 9; t <= true; x <= -2.5e-300;
    bus_valid <= 'H'; bus_data <= "01ZX"; up <= "0010"; one <= "1";
    check;
    for value in std_ulogic loop a <= value; bus_valid <= value; check; end loop;
    s <= "01" & (67 downto 0 => '1'); i <= 2147483647; r <= 0; t <= false; x <= 1.0 / 3.0;
    b <= '0'; d <= "00001"; u <= x"80"; c <= "100000000"; up <= "1000"; one <= "-";
    check;
    report "all kinds the same";
    wait;
  end process;
end architecture;

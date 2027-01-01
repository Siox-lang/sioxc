library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity twin is
  port (clk : in std_logic; d : in unsigned(7 downto 0); q : out unsigned(7 downto 0);
        changes : out integer range 0 to 1000);
end entity;
architecture a of twin is
  signal held : unsigned(7 downto 0); signal count : integer range 0 to 1000 := 0;
begin
  q <= held; changes <= count;
  process (clk) begin
    if rising_edge(clk) then
      if to_x01(std_logic_vector(held)) /= to_x01(std_logic_vector(d)) then count <= count + 1; end if;
      held <= d;
    end if;
  end process;
end architecture;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity tb is end entity;
architecture t of tb is
  constant stages : integer := 20;
  type bytes is array (0 to stages) of unsigned(7 downto 0);
  type counts is array (1 to stages) of integer range 0 to 1000;
  signal clk : std_logic := '0';
  signal line, twins : bytes := (others => x"00");
  signal changed : counts := (others => 0);
begin
  chain : for i in 1 to stages generate
    dut : entity work.stage port map (clk, line(i - 1), line(i), changed(i));
    other : entity work.twin port map (clk, twins(i - 1), twins(i), open);
  end generate;
  process begin
    wait for 1 ns;
    for step in 1 to 60 loop
      line(0) <= to_unsigned((step * 37) mod 256, 8); twins(0) <= to_unsigned((step * 37) mod 256, 8);
      wait for 1 ns; clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns;
      for i in 1 to stages loop
        assert to_string(line(i)) = to_string(twins(i))
          report "stage " & integer'image(i) & " in step " & integer'image(step) severity failure;
      end loop;
    end loop;
    report "stages end with " & integer'image(to_integer(line(1))) & " and "
      & integer'image(to_integer(line(stages)));
    wait;
  end process;
end architecture;

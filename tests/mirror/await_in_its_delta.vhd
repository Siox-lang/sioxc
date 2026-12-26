library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity reg is port (clk : in bit; d : in unsigned(7 downto 0); q : out unsigned(7 downto 0)); end;
architecture a of reg is
  signal r : unsigned(7 downto 0) := (others => '0');
begin
  process (clk) begin if clk'event and clk = '1' then r <= d; end if; end process;
  q <= r;
end;
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity edge is end;
architecture t of edge is
  signal clk : bit := '0';
  signal d : unsigned(7 downto 0) := to_unsigned(1, 8);
  signal q : unsigned(7 downto 0);
begin
  u : entity work.reg port map (clk => clk, d => d, q => q);
  clk <= not clk after 5 ns;
  process begin
    wait until clk'event and clk = '1'; report "first edge " & integer'image(to_integer(q));
    d <= to_unsigned(7, 8);
    wait until clk'event and clk = '0'; report "fallen " & integer'image(to_integer(q));
    wait until clk'event and clk = '1'; report "second edge " & integer'image(to_integer(q));
    wait until clk'event and clk = '0'; report "fallen " & integer'image(to_integer(q));
    d <= to_unsigned(9, 8);
    wait until clk'event and clk = '1' for 100 ns; report "third edge " & integer'image(to_integer(q));
    wait until q = 9; report "met with " & integer'image(to_integer(q));
    wait for 100 ns; report "later " & integer'image(to_integer(q));
    std.env.finish;
  end process;
end;

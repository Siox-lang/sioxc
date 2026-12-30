library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity cases is end entity;
architecture test of cases is begin
  p : process
    variable u : unsigned(3 downto 0);
    variable part : unsigned(3 downto 0) := "1X0Z";
  begin
    case u is when "0000" => report "unset zero"; when others => report "unset other"; end case;
    case part is when "1000" => report "part eight"; when others => report "part other"; end case;
    if u = 0 then report "if zero"; else report "if other"; end if;
    wait;
  end process;
end architecture;

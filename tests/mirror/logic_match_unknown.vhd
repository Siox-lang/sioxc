library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity decode is port (u : in unsigned(3 downto 0); y : out integer); end entity;
architecture rtl of decode is begin
  process (all) begin
    case u is when "0000" => y <= 0; when "1000" => y <= 8; when others => y <= 99; end case;
  end process;
end architecture;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity cases is end entity;
architecture test of cases is
  signal u : unsigned(3 downto 0);
  signal y : integer;
  function kind(u : unsigned(3 downto 0)) return integer is begin
    case u is
      when "0000" => return 0;
      when "0001" | "0010" | "0011" | "0100" | "0101" | "0110" | "0111" => return 7;
      when "1000" | "1001" => return 8;
      when others => return 99;
    end case;
  end function;
begin
  d : entity work.decode port map (u => u, y => y);
  p : process
    variable s : signed(3 downto 0);
    procedure show(name : string) is begin
      report name & " " & integer'image(kind(u)) & " " & integer'image(y);
    end procedure;
  begin
    wait for 1 ns; show("unset");
    u <= "1X0Z"; wait for 1 ns; show("part");
    u <= "0X0Z"; wait for 1 ns; show("low");
    u <= "1000"; wait for 1 ns; show("eight");
    u <= "0000"; wait for 1 ns; show("zero");
    case s is when "1111" | "0000" | "0001" => report "s in"; when others => report "s other"; end case;
    wait;
  end process;
end architecture;

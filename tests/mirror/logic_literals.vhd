library ieee; use ieee.std_logic_1164.all;
entity uses is
  port (v : in std_logic_vector(0 to 7); a : out std_logic_vector(0 to 7); b : out std_logic);
end entity;
architecture rtl of uses is begin
  a <= v or "00001111";
  with v select b <= '1' when "10000001", 'Z' when x"8F", '0' when others;
end architecture;

library ieee; use ieee.std_logic_1164.all;
entity hardware is end entity;
architecture test of hardware is
  signal v : std_logic_vector(0 to 7) := "10000001"; signal a : std_logic_vector(0 to 7); signal b : std_logic;
begin
  d : entity work.uses port map (v, a, b);
  process begin
    wait for 1 ns; report to_string(a) & " " & std_logic'image(b);
    v <= x"8F"; wait for 1 ns; report to_string(a) & " " & std_logic'image(b);
    v <= "1000000X"; wait for 1 ns; report to_string(a) & " " & std_logic'image(b);
    wait;
  end process;
end architecture;

library ieee; use ieee.std_logic_1164.all;
entity arrays is end entity;
architecture test of arrays is begin
  p : process
    variable v : std_logic_vector(0 to 7) := "10000001"; variable b : bit_vector(0 to 7) := "10000001";
    variable w : std_logic_vector(0 to 7); variable c : bit_vector(0 to 7);
  begin
    w := v or "00001111"; report to_string(w); w := "00001111" or v; report to_string(w);
    w := v and x"0F"; report to_string(w); w := v xor "0Z01LH-X"; report to_string(w);
    c := b or "00001111"; report to_string(c);
    report boolean'image(v = "10000001") & " " & boolean'image(v = x"81") & " " & boolean'image(v /= "10000000");
    v(0 to 3) := v(0 to 3) or "0110"; report to_string(v);
    case v is when "10000001" => report "old"; when "11100001" => report "new"; when others => report "other"; end case;
    case b is when x"18" => report "no"; when x"81" => report "yes"; when others => report "other"; end case;
    wait;
  end process;
end architecture;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity numbers is end entity;
architecture test of numbers is begin
  p : process
    variable u, x, y : unsigned(7 downto 0) := "10000001"; variable s, t : signed(7 downto 0) := "10000001";
  begin
    x := u + "0001"; t := s + "0001";
    report integer'image(to_integer(x)) & " " & integer'image(to_integer(t));
    report boolean'image(u = "10000001") & " " & boolean'image(u = "010000001") & " "
      & boolean'image(u > "0001") & " " & boolean'image("0001" < u);
    report boolean'image(s < "0001") & " " & boolean'image(s = "110000001");
    x := u or "00001111"; y := "00001111" and u; report to_string(x) & " " & to_string(y);
    report integer'image(to_integer(unsigned'("0101"))) & " " & integer'image(to_integer(signed'("1101")));
    report to_string(unsigned'("1X0Z"));
    wait;
  end process;
end architecture;

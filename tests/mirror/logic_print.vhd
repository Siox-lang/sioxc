library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity digits is end entity;
architecture test of digits is
  signal u : unsigned(7 downto 0);
begin
  process begin
    wait for 1 ns;
    u <= "UUUUUUUU"; wait for 1 ns; report to_string(u) & " " & to_hstring(u) & " " & to_ostring(u);
    u <= "1X0Z0011"; wait for 1 ns; report to_string(u) & " " & to_hstring(u) & " " & to_ostring(u);
    u <= "ZZZZ0101"; wait for 1 ns; report to_string(u) & " " & to_hstring(u) & " " & to_ostring(u);
    u <= "ZZZZZZZZ"; wait for 1 ns; report to_string(u) & " " & to_hstring(u) & " " & to_ostring(u);
    u <= "LHLHUUUU"; wait for 1 ns; report to_string(u) & " " & to_hstring(u) & " " & to_ostring(u);
    u <= "----0001"; wait for 1 ns; report to_string(u) & " " & to_hstring(u) & " " & to_ostring(u);
    u <= "W1100HL0"; wait for 1 ns; report to_string(u) & " " & to_hstring(u) & " " & to_ostring(u);
    u <= "0000000X"; wait for 1 ns; report to_string(u) & " " & to_hstring(u) & " " & to_ostring(u);
    wait;
  end process;
end architecture;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity unset is end entity;
architecture test of unset is
  signal u : unsigned(3 downto 0);
  signal w : signed(69 downto 0);
begin
  process begin
    wait for 1 ns;
    report to_string(u) & " " & to_hstring(u);
    report to_string(w) & " " & to_hstring(w);
    wait;
  end process;
end architecture;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity partial is end entity;
architecture test of partial is begin
  p : process
    variable a : unsigned(1 downto 0) := "ZZ"; variable b : unsigned(4 downto 0) := "ZZZZZ";
    variable c : unsigned(4 downto 0) := "X1010"; variable d : signed(2 downto 0) := "1Z0";
  begin
    report to_hstring(a) & " " & to_hstring(b) & " " & to_hstring(c) & " " & to_hstring(d);
    report to_ostring(a) & " " & to_ostring(b) & " " & to_ostring(c) & " " & to_ostring(d);
    wait;
  end process;
end architecture;

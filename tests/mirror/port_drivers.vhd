library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity dut is port (a: in std_logic; v: in std_logic_vector(0 to 3); u: in unsigned(3 downto 0);
  y: out std_logic; w: out std_logic_vector(0 to 3); z: out unsigned(3 downto 0)); end;
architecture rtl of dut is begin y <= a; w <= v; z <= u; end;
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity tb is end;
architecture sim of tb is
  signal x, k: std_logic := '0';
  signal a, y: std_logic; signal v, w: std_logic_vector(0 to 3); signal u, z: unsigned(3 downto 0);
  -- As `print!` shows an `unsigned`: a number where every element is one.
  function num(v: unsigned) return string is
  begin if is_x(v) then return to_string(v); end if; return integer'image(to_integer(v)); end;
  procedure show(n: integer; a: std_logic; v: std_logic_vector; u: unsigned; y: std_logic; w: std_logic_vector; z: unsigned) is
  begin report integer'image(n) & " " & std_logic'image(a) & " " & to_string(v) & " " & num(u) & " " & std_logic'image(y) & " " & to_string(w) & " " & num(z); end;
begin
  e: entity work.dut port map (a, v, u, y, w, z);
  a <= x; v <= "0101"; u <= to_unsigned(3, 4);
  a <= k; v <= "01ZZ";
  process begin
    a <= 'Z'; u <= "ZZZZ"; v(0) <= 'Z'; wait for 1 ns; show(1, a, v, u, y, w, z);
    a <= '1'; wait for 1 ns; show(2, a, v, u, y, w, z);
    x <= '1'; k <= '1'; v(0) <= '1'; u <= to_unsigned(7, 4); wait for 1 ns; show(3, a, v, u, y, w, z);
    x <= 'Z'; k <= 'Z'; a <= 'L'; u <= to_unsigned(3, 4); wait for 1 ns; show(4, a, v, u, y, w, z);
    a <= 'Z'; wait for 1 ns; show(5, a, v, u, y, w, z);
    wait;
  end process;
  process begin
    for i in 1 to 5 loop
      wait until a'event;
      report "event " & std_logic'image(a'last_value) & " " & std_logic'image(a);
    end loop;
    wait;
  end process;
end;

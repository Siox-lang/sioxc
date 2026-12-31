library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;

entity bitwise_one_length is end entity;

architecture t of bitwise_one_length is
begin
  process
    variable a : unsigned(4 downto 0) := to_unsigned(17, 5);
    variable b : unsigned(4 downto 0) := to_unsigned(7, 5);
    variable c : unsigned(2 downto 0) := to_unsigned(5, 3);
    variable s : signed(4 downto 0) := to_signed(-3, 5);
    function n(v : unsigned) return string is
    begin
      return integer'image(to_integer(v));
    end function;
  begin
    report n(a and b) & " " & n(a or b) & " " & n(a xor b);
    report n(a nand b) & " " & n(a nor b) & " " & n(a xnor b);
    report n(a and resize(c, 5)) & " " & integer'image(to_integer(s and resize(signed(c), 5)));
    report n(a + c) & " " & boolean'image(c < a) & " " & boolean'image(c = 5);
    -- `a and c` stops: arguments of "and" are not of the same length.
    wait;
  end process;
end architecture;

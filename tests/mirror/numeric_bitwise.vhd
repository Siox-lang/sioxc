-- numeric: the twin of numeric_bitwise.siox.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity ofunsigned is end;
architecture t of ofunsigned is begin
  process
    variable a : unsigned(7 downto 0) := x"CA"; variable b : unsigned(7 downto 0) := x"5C";
    variable m : unsigned(7 downto 0);
  begin
    report "and " & integer'image(to_integer(a and b)) & " or " & integer'image(to_integer(a or b)) & " xor " & integer'image(to_integer(a xor b));
    report "nand " & integer'image(to_integer(a nand b)) & " nor " & integer'image(to_integer(a nor b)) & " xnor " & integer'image(to_integer(a xnor b));
    report "not " & integer'image(to_integer(not a)) & " not not " & integer'image(to_integer(not (not a)));
    m := a and x"0F"; report "masked with a literal " & integer'image(to_integer(m));
    m := (a and x"F0") or (b and x"0F"); report "merged " & integer'image(to_integer(m));
    m := a xor a; report "with itself " & integer'image(to_integer(m));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity ofsigned is end;
architecture t of ofsigned is begin
  process
    variable s : signed(7 downto 0) := x"CA"; variable t : signed(7 downto 0) := x"5C";
  begin
    report "operands " & integer'image(to_integer(s)) & " " & integer'image(to_integer(t));
    report "and " & integer'image(to_integer(s and t)) & " or " & integer'image(to_integer(s or t)) & " xor " & integer'image(to_integer(s xor t));
    report "nand " & integer'image(to_integer(s nand t)) & " nor " & integer'image(to_integer(s nor t)) & " xnor " & integer'image(to_integer(s xnor t));
    report "not " & integer'image(to_integer(not s)) & " is minus one less " & integer'image(to_integer(-s - 1));
    wait;
  end process;
end;

entity ofbit is end;
architecture t of ofbit is begin
  process
    variable o : bit := '0'; variable i : bit := '1';
  begin
    report "and " & bit'image(o and o) & " " & bit'image(o and i) & " " & bit'image(i and o) & " " & bit'image(i and i);
    report "or " & bit'image(o or o) & " " & bit'image(o or i) & " " & bit'image(i or o) & " " & bit'image(i or i);
    report "xor " & bit'image(o xor o) & " " & bit'image(o xor i) & " " & bit'image(i xor o) & " " & bit'image(i xor i);
    report "nand " & bit'image(o nand o) & " " & bit'image(o nand i) & " " & bit'image(i nand o) & " " & bit'image(i nand i);
    report "nor " & bit'image(o nor o) & " " & bit'image(o nor i) & " " & bit'image(i nor o) & " " & bit'image(i nor i);
    report "xnor " & bit'image(o xnor o) & " " & bit'image(o xnor i) & " " & bit'image(i xnor o) & " " & bit'image(i xnor i);
    report "not " & bit'image(not o) & " " & bit'image(not i);
    wait;
  end process;
end;

entity ofbool is end;
architecture t of ofbool is begin
  process
    variable f : boolean := false; variable t : boolean := true;
  begin
    report "and " & boolean'image(f and f) & " " & boolean'image(f and t) & " " & boolean'image(t and f) & " " & boolean'image(t and t);
    report "or " & boolean'image(f or f) & " " & boolean'image(f or t) & " " & boolean'image(t or f) & " " & boolean'image(t or t);
    report "xor " & boolean'image(f xor f) & " " & boolean'image(f xor t) & " " & boolean'image(t xor f) & " " & boolean'image(t xor t);
    report "nand " & boolean'image(f nand f) & " " & boolean'image(f nand t) & " " & boolean'image(t nand f) & " " & boolean'image(t nand t);
    report "nor " & boolean'image(f nor f) & " " & boolean'image(f nor t) & " " & boolean'image(t nor f) & " " & boolean'image(t nor t);
    report "xnor " & boolean'image(f xnor f) & " " & boolean'image(f xnor t) & " " & boolean'image(t xnor f) & " " & boolean'image(t xnor t);
    report "not " & boolean'image(not f) & " " & boolean'image(not t);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity ofarrays is end;
architecture t of ofarrays is begin
  process
    variable a : std_logic_vector(3 downto 0) := "1100"; variable b : std_logic_vector(3 downto 0) := "1010";
    variable c : bit_vector(3 downto 0) := "1100"; variable d : bit_vector(3 downto 0) := "1010";
  begin
    report "logic " & to_string(a and b) & " " & to_string(a or b) & " " & to_string(a xor b) & " " & to_string(not a);
    report "ends " & std_logic'image(a(3)) & " " & std_logic'image(a(0)) & " equal " & boolean'image(a = b);
    report "bit " & to_string(c and d) & " " & to_string(c or d) & " " & to_string(c xor d) & " " & to_string(not c);
    report "ends " & bit'image(c(3)) & " " & bit'image(c(0)) & " equal " & boolean'image(c = d);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity folded is end;
architecture t of folded is begin
  process
    variable a : unsigned(3 downto 0) := x"B";
    variable all_v : std_logic := '1'; variable any : std_logic := '0'; variable odd : std_logic := '0';
  begin
    for i in 0 to 3 loop all_v := all_v and a(i); any := any or a(i); odd := odd xor a(i); end loop;
    report "1011: and " & std_logic'image(all_v) & " or " & std_logic'image(any) & " xor " & std_logic'image(odd);
    a := x"F"; all_v := '1'; any := '0'; odd := '0';
    for i in 0 to 3 loop all_v := all_v and a(i); any := any or a(i); odd := odd xor a(i); end loop;
    report "1111: and " & std_logic'image(all_v) & " or " & std_logic'image(any) & " xor " & std_logic'image(odd);
    a := x"0"; all_v := '1'; any := '0'; odd := '0';
    for i in 0 to 3 loop all_v := all_v and a(i); any := any or a(i); odd := odd xor a(i); end loop;
    report "0000: and " & std_logic'image(all_v) & " or " & std_logic'image(any) & " xor " & std_logic'image(odd);
    wait;
  end process;
end;

entity groupedbool is end;
architecture t of groupedbool is begin
  process
    variable t : boolean := true; variable f : boolean := false;
  begin
    report "t or f and f = " & boolean'image(t or (f and f));
    report "f and f or t = " & boolean'image((f and f) or t);
    report "t xor t and f = " & boolean'image(t xor (t and f));
    report "t or t xor t = " & boolean'image(t or (t xor t));
    report "f nor f and f = " & boolean'image(f nor (f and f));
    report "not f and f = " & boolean'image(not f and f);
    report "not t or t = " & boolean'image(not t or t);
    report "f == f and f = " & boolean'image(f = f and f);
    report "t and t and f = " & boolean'image(t and t and f) & " f or f or t = " & boolean'image(f or f or t);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity groupedvector is end;
architecture t of groupedvector is begin
  process
    variable a : unsigned(7 downto 0) := x"CA"; variable b : unsigned(7 downto 0) := x"5C";
    variable c : unsigned(7 downto 0) := x"0F"; variable n : integer := 1;
  begin
    report "a or b and c = " & integer'image(to_integer(a or (b and c)));
    report "a xor b and c = " & integer'image(to_integer(a xor (b and c)));
    report "a or b xor c = " & integer'image(to_integer(a or (b xor c)));
    report "not a and c = " & integer'image(to_integer(not a and c));
    report "a + b and c = " & integer'image(to_integer(a + b and c));
    report "a and b + c = " & integer'image(to_integer(a and b + c));
    report "a << n + 1 = " & integer'image(to_integer(a sll n + 1));
    report "a + b << n = " & integer'image(to_integer(a + b sll n));
    report "a << 1 and c = " & integer'image(to_integer(a sll 1 and c));
    report "a and c << 1 = " & integer'image(to_integer(a and c sll 1));
    report "a << 1 < b = " & boolean'image(a sll 1 < b);
    report "a < b or c < a = " & boolean'image(a < b or c < a);
    wait;
  end process;
end;

-- The twins of types_convert.siox.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity convertwidth is end;
architecture t of convertwidth is
begin
  process
    variable u : unsigned(7 downto 0) := to_unsigned(200, 8); variable s : signed(7 downto 0) := to_signed(-56, 8);
    variable w : unsigned(15 downto 0) := x"0000"; variable x : signed(15 downto 0) := x"0000";
  begin
    report "wider " & integer'image(to_integer(resize(u, 16))) & " " & integer'image(to_integer(resize(s, 16)));
    w := resize(u, 16) + 100; x := resize(s, 16) - 100;
    report "and room for more " & integer'image(to_integer(w)) & " " & integer'image(to_integer(x));
    report "narrower " & integer'image(to_integer(resize(u, 4))) & " " & integer'image(to_integer(resize(w, 8)));
    s := to_signed(-3, 8); report "signed narrower " & integer'image(to_integer(resize(s, 4))) & " " & integer'image(to_integer(resize(resize(s, 16), 8)));
    s := to_signed(5, 8); report "signed narrower " & integer'image(to_integer(resize(s, 4)));
    report "lengths " & integer'image(resize(u, 12)'length) & " " & integer'image(resize(s, 4)'length);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity convertsign is end;
architecture t of convertsign is
begin
  process
    variable u : unsigned(7 downto 0) := to_unsigned(200, 8); variable s : signed(7 downto 0) := to_signed(-3, 8);
  begin
    report "as signed " & integer'image(to_integer(signed(u))) & " as unsigned " & integer'image(to_integer(unsigned(s)));
    u := to_unsigned(100, 8); s := to_signed(100, 8);
    report "below the sign bit " & integer'image(to_integer(signed(u))) & " " & integer'image(to_integer(unsigned(s)));
    u := unsigned(signed(u) - 101); report "through signed and back " & integer'image(to_integer(u));
    report "top bit " & std_logic'image(u(7)) & " negative " & boolean'image(signed(u) < 0);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity convertinteger is end;
architecture t of convertinteger is
begin
  process
    variable n : integer := 77;
    variable u : unsigned(7 downto 0) := to_unsigned(250, 8);
  begin
    report "fits " & integer'image(to_integer(to_unsigned(n, 8))) & " " & integer'image(to_integer(to_signed(0 - n, 8)));
    n := 255; report "largest " & integer'image(to_integer(to_unsigned(n, 8)));
    n := -128; report "lowest " & integer'image(to_integer(to_signed(n, 8)));
    n := 300; report "300 in 8 bits " & integer'image(to_integer(to_unsigned(n, 8)));
    n := 200; report "200 in 8 bits signed " & integer'image(to_integer(to_signed(n, 8)));
    n := to_integer(u) + 10; report "as an integer it does not wrap " & integer'image(n);
    n := to_integer(u + 10); report "as a vector it does " & integer'image(n);
    wait;
  end process;
end;

entity convertreal is end;
architecture t of convertreal is
begin
  process
    variable n : integer := 7; variable r : real := 0.0;
  begin
    r := real(n) / 2.0; report "7 / 2 as integers " & integer'image(n / 2) & " as reals times 4 " & integer'image(integer(r * 4.0));
    report "compared " & boolean'image(r > 3.0) & " " & boolean'image(r < 3.5) & " " & boolean'image(r = 3.5);
    r := -6.0; n := integer(r); report "a whole negative " & integer'image(n);
    r := real(n * n) + 0.0; report "and back " & integer'image(integer(r));
    n := integer(1000000.0) + integer(-2.0); report "literals " & integer'image(n);
    wait;
  end process;
end;

entity textchar is end;
architecture t of textchar is
begin
  process
    variable c : character := 'x'; variable d : character := 'a';
    variable n : integer := 0;
    variable cs : string(1 to 5) := ('a', 'Z', '0', ' ', '~');
  begin
    report "c " & c & " d " & d & " codes " & integer'image(character'pos(c)) & " " & integer'image(character'pos(d));
    report "equal " & boolean'image(c = 'x') & " unequal " & boolean'image(c /= d) & " below " & boolean'image(d < c) & " above " & boolean'image(d > c);
    d := c; report "assigned " & d & " equal " & boolean'image(c = d);
    for i in cs'range loop
      n := n + character'pos(cs(i));
      if cs(i) < 'a' then report "below a: [" & cs(i) & "] " & integer'image(character'pos(cs(i))); end if;
    end loop;
    report "sum of codes " & integer'image(n);
    wait;
  end process;
end;

entity textstring is end;
architecture t of textstring is
begin
  process
    variable s : string(1 to 5) := "hello";
    variable n : integer := 0;
    variable t : string(1 to 5) := "     ";
  begin
    report "s " & s & " first " & s(1) & " last " & s(5) & " length " & integer'image(s'length);
    report "equal " & boolean'image(s = "hello") & " " & boolean'image(s = "hellp") & " unequal " & boolean'image(s /= "hello");
    s(1) := 'j'; report "one character written: " & s;
    for i in s'range loop if s(i) = 'l' then n := n + 1; end if; end loop;
    report integer'image(n) & " times l";
    t := s; t(5) := 'y'; report "a copy " & t & " of " & s;
    report "a slice [" & s(2 to 4) & "] [" & t(4 to 5) & "]";
    s(1 to 2) := "he"; report "a slice written: " & s;
    s := "world"; report "all written: " & s & " equal " & boolean'image(s = t);
    wait;
  end process;
end;

entity textsignal is end;
architecture t of textsignal is
  signal msg : string(1 to 5) := "hello";
begin
  reader : process begin wait on msg; wait for 1 ns; report "reader " & msg; wait; end process;
  process begin
    msg(5) <= '!'; msg(1) <= 'H'; report "written, still " & msg;
    wait for 0 fs; report "a delta later " & msg;
    msg <= "world"; msg(3) <= 'u'; report "still " & msg & " is hello " & boolean'image(msg = "Hell!");
    wait for 0 fs; report "a delta later " & msg & " slice " & msg(2 to 4);
    msg(1) <= msg(5); msg(5) <= msg(1);
    wait for 0 fs; report "exchanged " & msg;
    wait;
  end process;
end;

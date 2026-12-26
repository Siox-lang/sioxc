-- OPEN: the twin of logic_to_integer_metavalue.siox; see there for what the two report.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity tointeger is end;
architecture t of tointeger is
  type vals_t is array (0 to 8) of std_logic;
  constant VALS : vals_t := ('U', 'X', '0', '1', 'Z', 'W', 'L', 'H', '-');
begin
  process
    variable a : unsigned(3 downto 0);
    variable g : signed(3 downto 0);
  begin
    for k in 0 to 8 loop
      a := "0101";
      a(1) := VALS(k);
      g := "1101";
      g(1) := VALS(k);
      report std_logic'image(VALS(k)) & ": unsigned " & integer'image(to_integer(a)) & " signed " & integer'image(to_integer(g));
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity unknownaddress is end;
architecture t of unknownaddress is
  type mem_t is array (0 to 3) of integer;
begin
  process
    variable mem : mem_t := (10, 11, 12, 13);
    variable addr : unsigned(1 downto 0) := "1X";
  begin
    report "address ""1X"" reads " & integer'image(mem(to_integer(addr)));
    addr := "H1";
    report "address ""H1"" reads " & integer'image(mem(to_integer(addr)));
    wait;
  end process;
end;

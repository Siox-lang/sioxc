-- The twin of logic_to_integer_metavalue.siox: to_integer of a vector that holds a metavalue.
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

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity rom is
  port (addr : in unsigned(1 downto 0); level : in signed(3 downto 0); data : out integer := 0; number : out integer := 0);
end;
architecture a of rom is
  type mem_t is array (0 to 3) of integer;
  constant mem : mem_t := (10, 11, 12, 13);
begin
  data <= mem(to_integer(addr));
  number <= to_integer(level);
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity memoryindesign is end;
architecture t of memoryindesign is
  signal addr : unsigned(1 downto 0) := "10"; signal level : signed(3 downto 0) := "1101";
  signal data : integer := 0; signal number : integer := 0;
begin
  u : entity work.rom port map (addr => addr, level => level, data => data, number => number);
  process begin
    wait for 1 ns; report "address ""10"" gives " & integer'image(data) & ", level ""1101"" is " & integer'image(number);
    addr <= "1X"; level <= "1Z01"; wait for 1 ns; report "address ""1X"" gives " & integer'image(data) & ", level ""1Z01"" is " & integer'image(number);
    addr <= "H1"; level <= "HH0H"; wait for 1 ns; report "address ""H1"" gives " & integer'image(data) & ", level ""HH0H"" is " & integer'image(number);
    addr <= "UU"; level <= "0000"; wait for 1 ns; report "address ""UU"" gives " & integer'image(data) & ", level ""0000"" is " & integer'image(number);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity longvector is end;
architecture t of longvector is
begin
  process
    variable w : unsigned(69 downto 0) := to_unsigned(5, 70);
    variable g : signed(69 downto 0) := to_signed(-5, 70);
  begin
    report "known: " & integer'image(to_integer(w)) & " " & integer'image(to_integer(g));
    w(69) := 'X'; g(3) := 'U';
    report "with a metavalue: " & integer'image(to_integer(w)) & " " & integer'image(to_integer(g));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity direct is
  port (addr : in unsigned(1 downto 0); data : out integer := 0);
end;
architecture a of direct is
  type mem_t is array (0 to 3) of integer;
  constant mem : mem_t := (10, 11, 12, 13);
begin
  data <= mem(to_integer(addr));
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity vectorasindex is end;
architecture t of vectorasindex is
  type mem_t is array (0 to 3) of integer;
  signal addr : unsigned(1 downto 0) := "X1"; signal data : integer := 0;
  signal table : mem_t := (20, 21, 22, 23);
begin
  u : entity work.direct port map (addr => addr, data => data);
  process
    variable mem : mem_t := (10, 11, 12, 13);
    variable v : unsigned(1 downto 0) := "1X";
  begin
    report "variable ""1X"" reads " & integer'image(mem(to_integer(v))) & ", signal ""X1"" reads " & integer'image(table(to_integer(addr)));
    mem(to_integer(v)) := 99;
    report "written at ""1X"": " & integer'image(mem(0)) & " " & integer'image(mem(1)) & " " & integer'image(mem(2)) & " " & integer'image(mem(3));
    v := "H0";
    report "variable ""H0"" reads " & integer'image(mem(to_integer(v)));
    wait for 1 ns; report "design at ""X1"" gives " & integer'image(data);
    addr <= "ZZ"; wait for 1 ns; report "design at ""ZZ"" gives " & integer'image(data) & ", the test reads " & integer'image(table(to_integer(addr)));
    addr <= "1H"; wait for 1 ns; report "design at ""1H"" gives " & integer'image(data) & ", the test reads " & integer'image(table(to_integer(addr)));
    wait;
  end process;
end;

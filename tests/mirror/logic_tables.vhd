-- The twin of logic_tables.siox: the std_logic_1164 truth tables over all nine values.
library ieee; use ieee.std_logic_1164.all;
package logic_tables_p is
  type vals_t is array (0 to 8) of std_logic;
  constant VALS : vals_t := ('U', 'X', '0', '1', 'Z', 'W', 'L', 'H', '-');
  type uvals_t is array (0 to 8) of std_ulogic;
  constant UVALS : uvals_t := ('U', 'X', '0', '1', 'Z', 'W', 'L', 'H', '-');
end package;

library ieee; use ieee.std_logic_1164.all;
entity gates is port (a, b : in std_logic; x, n, i : out std_logic); end;
architecture a of gates is begin x <= a xor b; n <= a nand b; i <= not a; end;

library ieee; use ieee.std_logic_1164.all; use work.logic_tables_p.all;
entity tableand is end;
architecture t of tableand is
begin
  process
    variable a : std_logic;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      report std_logic'image(a) & " and:"
        & " " & std_logic'image(a and VALS(0))
        & " " & std_logic'image(a and VALS(1))
        & " " & std_logic'image(a and VALS(2))
        & " " & std_logic'image(a and VALS(3))
        & " " & std_logic'image(a and VALS(4))
        & " " & std_logic'image(a and VALS(5))
        & " " & std_logic'image(a and VALS(6))
        & " " & std_logic'image(a and VALS(7))
        & " " & std_logic'image(a and VALS(8));
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_tables_p.all;
entity tableor is end;
architecture t of tableor is
begin
  process
    variable a : std_logic;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      report std_logic'image(a) & " or:"
        & " " & std_logic'image(a or VALS(0))
        & " " & std_logic'image(a or VALS(1))
        & " " & std_logic'image(a or VALS(2))
        & " " & std_logic'image(a or VALS(3))
        & " " & std_logic'image(a or VALS(4))
        & " " & std_logic'image(a or VALS(5))
        & " " & std_logic'image(a or VALS(6))
        & " " & std_logic'image(a or VALS(7))
        & " " & std_logic'image(a or VALS(8));
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_tables_p.all;
entity tablexor is end;
architecture t of tablexor is
begin
  process
    variable a : std_logic;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      report std_logic'image(a) & " xor:"
        & " " & std_logic'image(a xor VALS(0))
        & " " & std_logic'image(a xor VALS(1))
        & " " & std_logic'image(a xor VALS(2))
        & " " & std_logic'image(a xor VALS(3))
        & " " & std_logic'image(a xor VALS(4))
        & " " & std_logic'image(a xor VALS(5))
        & " " & std_logic'image(a xor VALS(6))
        & " " & std_logic'image(a xor VALS(7))
        & " " & std_logic'image(a xor VALS(8));
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_tables_p.all;
entity tablenand is end;
architecture t of tablenand is
begin
  process
    variable a : std_logic;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      report std_logic'image(a) & " nand:"
        & " " & std_logic'image(a nand VALS(0))
        & " " & std_logic'image(a nand VALS(1))
        & " " & std_logic'image(a nand VALS(2))
        & " " & std_logic'image(a nand VALS(3))
        & " " & std_logic'image(a nand VALS(4))
        & " " & std_logic'image(a nand VALS(5))
        & " " & std_logic'image(a nand VALS(6))
        & " " & std_logic'image(a nand VALS(7))
        & " " & std_logic'image(a nand VALS(8));
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_tables_p.all;
entity tablenor is end;
architecture t of tablenor is
begin
  process
    variable a : std_logic;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      report std_logic'image(a) & " nor:"
        & " " & std_logic'image(a nor VALS(0))
        & " " & std_logic'image(a nor VALS(1))
        & " " & std_logic'image(a nor VALS(2))
        & " " & std_logic'image(a nor VALS(3))
        & " " & std_logic'image(a nor VALS(4))
        & " " & std_logic'image(a nor VALS(5))
        & " " & std_logic'image(a nor VALS(6))
        & " " & std_logic'image(a nor VALS(7))
        & " " & std_logic'image(a nor VALS(8));
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_tables_p.all;
entity tablexnor is end;
architecture t of tablexnor is
begin
  process
    variable a : std_logic;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      report std_logic'image(a) & " xnor:"
        & " " & std_logic'image(a xnor VALS(0))
        & " " & std_logic'image(a xnor VALS(1))
        & " " & std_logic'image(a xnor VALS(2))
        & " " & std_logic'image(a xnor VALS(3))
        & " " & std_logic'image(a xnor VALS(4))
        & " " & std_logic'image(a xnor VALS(5))
        & " " & std_logic'image(a xnor VALS(6))
        & " " & std_logic'image(a xnor VALS(7))
        & " " & std_logic'image(a xnor VALS(8));
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_tables_p.all;
entity tablenot is end;
architecture t of tablenot is
begin
  process begin
    report "not:"
        & " " & std_logic'image(not VALS(0))
        & " " & std_logic'image(not VALS(1))
        & " " & std_logic'image(not VALS(2))
        & " " & std_logic'image(not VALS(3))
        & " " & std_logic'image(not VALS(4))
        & " " & std_logic'image(not VALS(5))
        & " " & std_logic'image(not VALS(6))
        & " " & std_logic'image(not VALS(7))
        & " " & std_logic'image(not VALS(8));
    report "not not:"
        & " " & std_logic'image(not (not VALS(0)))
        & " " & std_logic'image(not (not VALS(1)))
        & " " & std_logic'image(not (not VALS(2)))
        & " " & std_logic'image(not (not VALS(3)))
        & " " & std_logic'image(not (not VALS(4)))
        & " " & std_logic'image(not (not VALS(5)))
        & " " & std_logic'image(not (not VALS(6)))
        & " " & std_logic'image(not (not VALS(7)))
        & " " & std_logic'image(not (not VALS(8)));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_tables_p.all;
entity tableunresolved is end;
architecture t of tableunresolved is
begin
  process
    variable a : std_ulogic;
  begin
    for k in 0 to 3 loop
      a := 'U';
      if k = 1 then a := '1'; end if;
      if k = 2 then a := 'Z'; end if;
      if k = 3 then a := 'L'; end if;
      report std_ulogic'image(a) & " and:"
        & " " & std_ulogic'image(a and UVALS(0))
        & " " & std_ulogic'image(a and UVALS(1))
        & " " & std_ulogic'image(a and UVALS(2))
        & " " & std_ulogic'image(a and UVALS(3))
        & " " & std_ulogic'image(a and UVALS(4))
        & " " & std_ulogic'image(a and UVALS(5))
        & " " & std_ulogic'image(a and UVALS(6))
        & " " & std_ulogic'image(a and UVALS(7))
        & " " & std_ulogic'image(a and UVALS(8));
      report std_ulogic'image(a) & " nor:"
        & " " & std_ulogic'image(a nor UVALS(0))
        & " " & std_ulogic'image(a nor UVALS(1))
        & " " & std_ulogic'image(a nor UVALS(2))
        & " " & std_ulogic'image(a nor UVALS(3))
        & " " & std_ulogic'image(a nor UVALS(4))
        & " " & std_ulogic'image(a nor UVALS(5))
        & " " & std_ulogic'image(a nor UVALS(6))
        & " " & std_ulogic'image(a nor UVALS(7))
        & " " & std_ulogic'image(a nor UVALS(8));
      report std_ulogic'image(a) & " xnor:"
        & " " & std_ulogic'image(a xnor UVALS(0))
        & " " & std_ulogic'image(a xnor UVALS(1))
        & " " & std_ulogic'image(a xnor UVALS(2))
        & " " & std_ulogic'image(a xnor UVALS(3))
        & " " & std_ulogic'image(a xnor UVALS(4))
        & " " & std_ulogic'image(a xnor UVALS(5))
        & " " & std_ulogic'image(a xnor UVALS(6))
        & " " & std_ulogic'image(a xnor UVALS(7))
        & " " & std_ulogic'image(a xnor UVALS(8))
        & " not " & std_ulogic'image(not a);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_tables_p.all;
entity hardxor is end;
architecture t of hardxor is
  signal a : std_logic := '0'; signal b : std_logic := '0'; signal x : std_logic := '0';
  signal n : std_logic := '0'; signal i : std_logic := '0';
begin
  u : entity work.gates port map (a => a, b => b, x => x, n => n, i => i);
  process
    variable r : vals_t;
  begin
    for k in 0 to 8 loop
      r := ('0', '0', '0', '0', '0', '0', '0', '0', '0');
      a <= VALS(k);
      for j in 0 to 8 loop b <= VALS(j); wait for 1 ns; r(j) := x; end loop;
      report std_logic'image(a) & " xor:"
        & " " & std_logic'image(r(0))
        & " " & std_logic'image(r(1))
        & " " & std_logic'image(r(2))
        & " " & std_logic'image(r(3))
        & " " & std_logic'image(r(4))
        & " " & std_logic'image(r(5))
        & " " & std_logic'image(r(6))
        & " " & std_logic'image(r(7))
        & " " & std_logic'image(r(8))
        & " not " & std_logic'image(i);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_tables_p.all;
entity hardnand is end;
architecture t of hardnand is
  signal a : std_logic := '0'; signal b : std_logic := '0'; signal x : std_logic := '0';
  signal n : std_logic := '0'; signal i : std_logic := '0';
begin
  u : entity work.gates port map (a => a, b => b, x => x, n => n, i => i);
  process
    variable r : vals_t;
  begin
    for k in 0 to 8 loop
      r := ('0', '0', '0', '0', '0', '0', '0', '0', '0');
      a <= VALS(k);
      for j in 0 to 8 loop b <= VALS(j); wait for 1 ns; r(j) := n; end loop;
      report std_logic'image(a) & " nand:"
        & " " & std_logic'image(r(0))
        & " " & std_logic'image(r(1))
        & " " & std_logic'image(r(2))
        & " " & std_logic'image(r(3))
        & " " & std_logic'image(r(4))
        & " " & std_logic'image(r(5))
        & " " & std_logic'image(r(6))
        & " " & std_logic'image(r(7))
        & " " & std_logic'image(r(8))
        & " not " & std_logic'image(i);
    end loop;
    wait;
  end process;
end;

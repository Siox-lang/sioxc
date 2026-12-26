-- The twin of open/types_design_while.siox: see there what differs.
package types_design_while_p is
  function log2 (n : integer) return integer;
end package;
package body types_design_while_p is
  function log2 (n : integer) return integer is
    variable r : integer := 0; variable v : integer := n;
  begin
    while v > 1 loop v := v / 2; r := r + 1; end loop;
    return r;
  end;
end package body;

use work.types_design_while_p.all;
entity log is port (n : in integer; y : out integer := 0; z : out integer := 0); end;
architecture a of log is
begin
  y <= log2(n);
  process (n)
    variable r : integer; variable v : integer;
  begin
    r := 0; v := n;
    while v > 1 loop v := v / 2; r := r + 1; end loop;
    z <= r;
  end process;
end;

entity designwhile is end;
architecture t of designwhile is
  signal n : integer := 8; signal y : integer := 0; signal z : integer := 0;
begin
  u : entity work.log port map (n => n, y => y, z => z);
  process begin
    wait for 1 ns; report "y " & integer'image(y) & " z " & integer'image(z);
    n <= 100; wait for 1 ns; report "y " & integer'image(y) & " z " & integer'image(z);
    wait;
  end process;
end;

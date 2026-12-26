-- The twin of open/types_design_recursion.siox: see there what differs.
package types_design_recursion_p is
  function fact (n : integer) return integer;
end package;
package body types_design_recursion_p is
  function fact (n : integer) return integer is begin
    if n <= 1 then return 1; end if; return n * fact(n - 1);
  end;
end package body;

use work.types_design_recursion_p.all;
entity factorial is port (n : in integer; y : out integer := 0); end;
architecture a of factorial is begin y <= fact(n); end;

entity designrecursion is end;
architecture t of designrecursion is
  signal n : integer := 4; signal y : integer := 0;
begin
  u : entity work.factorial port map (n => n, y => y);
  process begin wait for 1 ns; report "y " & integer'image(y); n <= 5; wait for 1 ns; report "y " & integer'image(y); wait; end process;
end;

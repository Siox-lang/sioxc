-- A testbench is a design of its own: one that never settles does not reach the others.

entity ring is port (y : out integer := 0); end;
architecture x of ring is
  signal k : integer := 0;
begin
  process (k) begin k <= k + 1; end process;
  y <= k;
end;

entity plain is end;
architecture t of plain is begin
  process
    variable v : integer := 1;
  begin
    wait for 1 ns; report "plain " & integer'image(v); wait;
  end process;
end;

entity spins is end;
architecture t of spins is
  signal y : integer := 0;
begin
  u : entity work.ring port map (y => y);
  process begin report "spins starts"; wait for 1 ns; report "spins got to 1ns"; wait; end process;
end;

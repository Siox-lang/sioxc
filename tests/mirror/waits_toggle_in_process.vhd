-- `clk = not clk after 5ns;` is one delayed write. Alone in a process it is made
-- again at each change of `clk`, as in `process (all)`: a clock. After a
-- wait it is made once: a process of Siox that waits runs its statements once.

entity togglealone is end;
architecture t of togglealone is
  signal clk : bit := '0';
begin
  gen : process (all) begin if now < 25 ns then clk <= not clk after 5 ns; end if; end process; -- NVC runs while a clock does
  reader : process begin for i in 0 to 3 loop wait on clk for 20 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " clk " & bit'image(clk); end loop; wait; end process;
end;

entity afterawait is end;
architecture t of afterawait is
  signal clk : bit := '0';
begin
  gen : process begin wait for 1 ns; clk <= not clk after 5 ns; wait; end process;
  reader : process begin for i in 0 to 3 loop wait on clk for 20 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " clk " & bit'image(clk); end loop; wait; end process;
end;

-- OPEN: `clk = not clk after 5ns;` as the first statement of a process.
-- VHDL: a process runs its statements once and waits for good (`wait;`): the
-- delayed write is made once, the clock toggles once, at 5 ns.
-- NVC: "0 at 5000000 clk '1'", then timeouts "1 at 25000000 clk '1'",
--      "2 at 45000000 clk '1'", "3 at 65000000 clk '1'".
-- Siox: takes it for a free-running clock (testing.md writes the clock of a
-- test this way: `clock: process { clk = not clk after 5ns; }`):
--      "0 at 5000000 clk '1'", "1 at 10000000 clk '0'", "2 at 15000000 clk '1'",
--      "3 at 20000000 clk '0'".
-- After a wait (AfterAWait) or in a loop with a wait (waits_clocks,
-- DelayedEdges) the same statement is one delayed write in Siox too.
-- In VHDL only the concurrent statement `clk <= not clk after 5 ns;` runs
-- free, for it is a process sensitive to clk.

entity togglealone is end;
architecture t of togglealone is
  signal clk : bit := '0';
begin
  gen : process begin clk <= not clk after 5 ns; wait; end process;
  reader : process begin for i in 0 to 3 loop wait on clk for 20 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " clk " & bit'image(clk); end loop; wait; end process;
end;

entity afterawait is end;
architecture t of afterawait is
  signal clk : bit := '0';
begin
  gen : process begin wait for 1 ns; clk <= not clk after 5 ns; wait; end process;
  reader : process begin for i in 0 to 3 loop wait on clk for 20 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " clk " & bit'image(clk); end loop; wait; end process;
end;

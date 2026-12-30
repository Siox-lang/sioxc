-- `clk = not clk after 5ns;` inside a process is one delayed write, made once:
-- a process runs its statements once. Only the statement outside a process
-- runs free, as VHDL's concurrent `clk <= not clk after 5 ns;` does.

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

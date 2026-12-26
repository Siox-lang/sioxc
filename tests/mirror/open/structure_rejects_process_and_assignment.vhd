-- REJECTED BY BOTH (no run to compare). A clocked process and a concurrent
-- assignment of one entity drive one integer output.
-- Siox: error[E-P014]: `ProcessAndAssign.u.y` is written by 2 processes, and at least one writes it clocked
-- NVC:  analyses; at elaboration "Fatal: (init): unresolved signal Y has multiple sources"
-- (the runner prints DIFFERS: Siox has no build, NVC has "== ProcessAndAssign / -> failed").
-- With std_logic VHDL accepts and Siox still rejects: open/structure_register_two_drivers.
entity both is port (clk : in bit; a : in integer; y : out integer := 0); end;
architecture a of both is begin
  process (clk) begin if clk'event and clk = '1' then y <= a; end if; end process;
  y <= a + 1;
end;
entity processandassign is end;
architecture t of processandassign is
  signal clk : bit := '0'; signal a : integer := 1; signal y : integer := 0;
begin
  u : entity work.both port map (clk => clk, a => a, y => y);
  process begin wait for 1 ns; report "y " & integer'image(y); wait; end process;
end;

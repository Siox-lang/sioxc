-- REJECTED BY BOTH (no run to compare). The test writes an integer signal that an instance drives as well.
-- Siox: error[E-P014]: `TestAndInstance.y` is driven by 2 conflicting sources
-- NVC:  analyses; at elaboration "Fatal: (init): unresolved signal Y has multiple sources"
-- (the runner prints DIFFERS: Siox has no build, NVC has "== TestAndInstance / -> failed").
-- With std_logic both accept and resolve (structure_test_is_a_driver: InstanceAndTest).
entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;
entity testandinstance is end;
architecture t of testandinstance is
  signal a : integer := 1; signal y : integer := 0;
begin
  u : entity work.inc port map (a => a, y => y);
  process begin wait for 1 ns; report "y " & integer'image(y); y <= 50; wait for 1 ns; report "y " & integer'image(y); a <= 2; wait for 1 ns; report "y " & integer'image(y); wait; end process;
end;

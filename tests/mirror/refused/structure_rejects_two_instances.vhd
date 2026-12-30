-- REJECTED BY BOTH (no run to compare). Two instances drive one integer signal.
-- Siox: error[E-P014]: `TwoInstances.y` is driven by 2 conflicting sources
-- NVC:  analyses; at elaboration "Fatal: (init): unresolved signal Y has multiple sources"
-- (the runner prints DIFFERS: Siox has no build, NVC has "== TwoInstances / -> failed").
-- With std_logic both accept and resolve (structure_drivers: Tristate).
entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;
entity twoinstances is end;
architecture t of twoinstances is
  signal a : integer := 1; signal y : integer := 0;
begin
  u1 : entity work.inc port map (a => a, y => y);
  u2 : entity work.inc port map (a => a, y => y);
  process begin wait for 1 ns; report "y " & integer'image(y); wait; end process;
end;

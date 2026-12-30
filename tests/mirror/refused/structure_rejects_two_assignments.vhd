-- REJECTED BY BOTH (no run to compare). An integer output assigned by two
-- concurrent assignments of one entity: two drivers of an unresolved signal.
-- Siox: error[E-P014]: `TwoDrivers.u.y` is driven by 2 conflicting sources
-- NVC:  analyses; at elaboration "Fatal: (init): unresolved signal Y has multiple sources"
-- (the runner prints DIFFERS: Siox has no build, NVC has "== TwoDrivers / -> failed").
-- With std_logic both accept and resolve (structure_drivers: TwoAssigns).
entity both is port (a : in integer; b : in integer; y : out integer := 0); end;
architecture a of both is begin y <= a; y <= b; end;
entity twodrivers is end;
architecture t of twodrivers is
  signal a : integer := 1; signal b : integer := 2; signal y : integer := 0;
begin
  u : entity work.both port map (a => a, b => b, y => y);
  process begin wait for 1 ns; report "y " & integer'image(y); wait; end process;
end;

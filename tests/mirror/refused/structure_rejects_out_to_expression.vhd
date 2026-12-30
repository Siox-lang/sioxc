-- REJECTED BY BOTH (no run to compare). An output port connected to an expression.
-- Siox: error[E-P018]: `y` is an `out` port, so it must be connected to a signal it can drive, not to a value
-- NVC:  Error: actual associated with port Y of mode OUT must be a static signal name or OPEN   (at analysis)
-- (the runner prints "SAME (0 tests, 0 lines)": neither side builds).
entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;
entity outtoexpr is end;
architecture t of outtoexpr is
  signal a : integer := 1; signal y : integer := 0;
begin
  u : entity work.inc port map (a => a, y => y + 1);
  process begin wait for 1 ns; report "y " & integer'image(y); wait; end process;
end;

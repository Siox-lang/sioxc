-- REJECTED BY BOTH (no run to compare). A connection to a port the entity does not have.
-- Siox: error[E-P001]: `Inc` has no port `b`
-- NVC:  Error: WORK.INC has no port named B   (at analysis)
-- (the runner prints "SAME (0 tests, 0 lines)": neither side builds).
entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;
entity nosuchport is end;
architecture t of nosuchport is
  signal a : integer := 1; signal y : integer := 0;
begin
  u : entity work.inc port map (a => a, b => a, y => y);
  process begin wait for 1 ns; report "y " & integer'image(y); wait; end process;
end;

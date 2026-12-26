-- REJECTED BY BOTH (no run to compare). An input port written inside its entity.
-- Siox: error[E-P004]: cannot assign to input port `a`
-- NVC:  Error: cannot assign to input port A   (at analysis)
-- (the runner prints "SAME (0 tests, 0 lines)": neither side builds).
entity bad is port (a : in integer; y : out integer := 0); end;
architecture a of bad is begin a <= 5; y <= a; end;
entity inputwritten is end;
architecture t of inputwritten is
  signal a : integer := 1; signal y : integer := 0;
begin
  u : entity work.bad port map (a => a, y => y);
  process begin wait for 1 ns; report "y " & integer'image(y); wait; end process;
end;

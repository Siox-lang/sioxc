-- OPEN: VHDL rejects, Siox accepts. The test writes an integer signal that an
-- instance drives as well: two sources of an unresolved signal.
-- Siox: builds and runs: y 2 / y 2 / y 3 / -> ok   (the write `y = 50` of the test is lost, without a word)
-- NVC:  analyses; at elaboration "Fatal: (init): unresolved signal Y has multiple sources" (-> failed)
-- Inside an entity Siox does reject it (open/structure_rejects_two_instances, E-P014).
-- For std_logic, where VHDL resolves, see open/structure_test_is_a_driver.
entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;
entity testandinstance is end;
architecture t of testandinstance is
  signal a : integer := 1; signal y : integer := 0;
begin
  u : entity work.inc port map (a => a, y => y);
  process begin wait for 1 ns; report "y " & integer'image(y); y <= 50; wait for 1 ns; report "y " & integer'image(y); a <= 2; wait for 1 ns; report "y " & integer'image(y); wait; end process;
end;

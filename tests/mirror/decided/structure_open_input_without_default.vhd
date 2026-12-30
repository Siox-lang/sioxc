-- OPEN: VHDL rejects, Siox accepts. An input port nothing connects. VHDL allows
-- that only for a port with a default expression; Siox has no port defaults and
-- gives every unconnected input the default of its type (0 here).
-- Siox: builds and runs: y 1 / -> ok
-- NVC:  Error: missing actual for port A of mode IN without a default expression   (at analysis)
-- With `a : in integer := 0` in the twin both agree (structure_instances: OpenIn).
entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;
entity opennodefault is end;
architecture t of opennodefault is
  signal y : integer := 0;
begin
  u : entity work.inc port map (y => y);
  process begin wait for 1 ns; report "y " & integer'image(y); wait; end process;
end;

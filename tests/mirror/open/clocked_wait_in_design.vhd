-- OPEN: a register written as a process that waits for the clock edge. Siox
-- rejects `await` in a design (E-P008); NVC runs it. See the .siox file.
entity regwait is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of regwait is
  signal r : integer := 0;
begin
  process begin wait until clk'event and clk = '1'; r <= d; end process;
  q <= r;
end;

entity waitstyle is end;
architecture t of waitstyle is
  signal clk : bit := '0'; signal d : integer := 5; signal q : integer := 0;
begin
  u : entity work.regwait port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 1 q " & integer'image(q);
    clk <= '0'; d <= 6; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 2 q " & integer'image(q);
    wait;
  end process;
end;

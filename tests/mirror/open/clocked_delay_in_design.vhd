-- OPEN: a register with a clock-to-output delay. Siox rejects `after` in a
-- design (E-P003); NVC runs it. See the .siox file.
entity regdelay is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of regdelay is
begin
  process (clk) begin if clk'event and clk = '1' then q <= d after 2 ns; end if; end process;
end;

entity clocktooutput is end;
architecture t of clocktooutput is
  signal clk : bit := '0'; signal d : integer := 5; signal q : integer := 0;
begin
  u : entity work.regdelay port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "1ns after the edge q " & integer'image(q);
    wait for 1 ns; report "2ns after q " & integer'image(q);
    wait for 0 fs; report "a delta later q " & integer'image(q);
    clk <= '0'; d <= 6; wait for 1 ns; clk <= '1'; wait for 1 ns; clk <= '0'; d <= 7; wait for 500 ps; clk <= '1';
    wait for 600 ps; report "at " & integer'image(now / 1 fs) & " q " & integer'image(q);
    wait for 2 ns; report "at " & integer'image(now / 1 fs) & " q " & integer'image(q);
    wait;
  end process;
end;

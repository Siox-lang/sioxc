-- OPEN: a design that never settles in one test fails the other tests of the
-- file as well in Siox; in VHDL each testbench runs by itself. See the .siox
-- file for both outputs.
entity reg is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of reg is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= d; end if; end process;
  q <= r;
end;

entity looping is port (clk : in bit; z : out integer := 0); end;
architecture a of looping is
  signal c : integer := 0;
begin
  process (clk, c) begin if clk'event and clk = '1' then c <= 0; else c <= c + 1; end if; end process;
  z <= c;
end;

entity sound is end;
architecture t of sound is
  signal clk : bit := '0'; signal d : integer := 5; signal q : integer := 0;
begin
  u : entity work.reg port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 1 q " & integer'image(q);
    clk <= '0'; d <= 6; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 q " & integer'image(q);
    wait;
  end process;
end;

entity unsettled is end;
architecture t of unsettled is
  signal clk : bit := '0'; signal z : integer := 0;
begin
  u : entity work.looping port map (clk => clk, z => z);
  process begin
    report "at start z " & integer'image(z);
    wait for 1 ns; report "after 1ns z " & integer'image(z);
    wait;
  end process;
end;

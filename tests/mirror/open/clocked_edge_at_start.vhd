-- OPEN: a register whose clock already stands at the active level at time
-- zero. Siox does not load it; NVC 1.23.1 loads it when the process is
-- `process (clk)` with `clk'event and clk = '1'`, and does not when it is
-- written with `rising_edge(clk)`. See the .siox file for both outputs.
entity reg is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of reg is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= d; end if; end process;
  q <= r;
end;

entity regfall is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of regfall is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '0' then r <= d; end if; end process;
  q <= r;
end;

entity regfn is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of regfn is
  signal r : integer := 0;
begin
  process (clk) begin if rising_edge(clk) then r <= d; end if; end process;
  q <= r;
end;

entity startshigh is end;
architecture t of startshigh is
  signal clk : bit := '1'; signal d : integer := 8; signal q : integer := 0;
begin
  u : entity work.reg port map (clk => clk, d => d, q => q);
  process begin
    report "at start q " & integer'image(q);
    wait for 1 ns; report "after 1ns q " & integer'image(q);
    clk <= '0'; wait for 1 ns; report "after the fall q " & integer'image(q);
    clk <= '1'; wait for 1 ns; report "after the rise q " & integer'image(q);
    wait;
  end process;
end;

entity startslow is end;
architecture t of startslow is
  signal clk : bit := '0'; signal d : integer := 4; signal q : integer := 0;
begin
  u : entity work.regfall port map (clk => clk, d => d, q => q);
  process begin
    report "at start q " & integer'image(q);
    wait for 1 ns; report "after 1ns q " & integer'image(q);
    clk <= '1'; wait for 1 ns; report "after the rise q " & integer'image(q);
    clk <= '0'; wait for 1 ns; report "after the fall q " & integer'image(q);
    wait;
  end process;
end;

entity byfunction is end;
architecture t of byfunction is
  signal clk : bit := '1'; signal d : integer := 8; signal q : integer := 0;
begin
  u : entity work.regfn port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; report "after 1ns q " & integer'image(q);
    clk <= '0'; wait for 1 ns; report "after the fall q " & integer'image(q);
    clk <= '1'; wait for 1 ns; report "after the rise q " & integer'image(q);
    wait;
  end process;
end;

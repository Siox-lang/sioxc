-- A signal of a design is checked against its range at the assignment, whatever the same
-- process assigns after it in that delta cycle.
entity hold is port (clk : in bit; n : in integer; q : out integer := 0); end;
architecture a of hold is
  signal r : integer range 0 to 9 := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= n; r <= 3; end if; end process;
  q <= r;
end;

entity backindelta is end;
architecture t of backindelta is
  signal clk : bit := '0'; signal n : integer := 10; signal q : integer := 0;
begin
  u : entity work.hold port map (clk => clk, n => n, q => q);
  process begin
    wait for 1 ns; report "q " & integer'image(q);
    clk <= '1'; report "edge written";
    wait for 1 ns; report "q " & integer'image(q);
    wait;
  end process;
end;

entity clamp is port (n : in integer; q : out integer := 0); end;
architecture a of clamp is
  signal r : integer range 0 to 9 := 0;
begin
  process (n) begin r <= n; if n > 9 then r <= 9; end if; end process;
  q <= r;
end;

entity defaultthenclamp is end;
architecture t of defaultthenclamp is
  signal n : integer := 4; signal q : integer := 0;
begin
  u : entity work.clamp port map (n => n, q => q);
  process begin
    wait for 1 ns; report "q " & integer'image(q);
    n <= 9; wait for 1 ns; report "q " & integer'image(q);
    n <= 12; report "12 written";
    wait for 1 ns; report "q " & integer'image(q);
    wait;
  end process;
end;

-- open (numeric): when a signal of a design is checked against its range.
-- Siox reports: `q 0`, `edge written`, `q 3`, ok. The range of a design's signal is checked when the
--   delta cycle commits, so the later `r = 3;` hides the 10.
-- NVC reports: `q 0`, `edge written`, failed: `value 10 outside of INTEGER range 0 to 9 for signal R`
--   at `r <= n;`. In VHDL the assignment is the error, whatever is assigned after it.
-- A `let` of the test itself Siox does check at the assignment (numeric_ranged: BackInRange).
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

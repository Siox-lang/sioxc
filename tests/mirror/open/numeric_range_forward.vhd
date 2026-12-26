-- open (numeric): a signal assigned from another signal alone, out of range. NVC is the lenient one.
-- Siox reports: `q 5`, `written n 5`, failed (10 does not fit `q`).
-- NVC reports: `q 5`, `written n 5`, `q 10`, ok. NVC 1.23.1 does not check the range in `q <= n;`
--   where the value is just another signal; with `q <= n + 0;` it fails as Siox does
--   (numeric_ranged_places: Driven). My reading of the standard is that the check is required.
entity narrow is port (n : in integer; q : out integer range 0 to 9 := 0); end;
architecture a of narrow is begin q <= n; end;

entity forward is end;
architecture t of forward is
  signal n : integer := 5; signal q : integer range 0 to 9 := 0;
begin
  u : entity work.narrow port map (n => n, q => q);
  process begin
    wait for 1 ns; report "q " & integer'image(q);
    n <= 10; report "written n " & integer'image(n);
    wait for 1 ns; report "q " & integer'image(q);
    wait;
  end process;
end;

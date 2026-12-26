-- open (numeric): an input port of a subtype fed by a wider signal. NVC is the lenient one.
-- Siox reports: `q 10`, `q 18`, `written n 9`, failed (10 does not fit the port `d`).
-- NVC reports: `q 10`, `q 18`, `written n 9`, `q 20`, ok: the port of `integer range 0 to 9` carries 10.
-- My reading of the standard: a signal is checked against its subtype when it is updated.
entity twice is port (d : in integer range 0 to 9; q : out integer := 0); end;
architecture a of twice is begin q <= d * 2; end;

entity taken is end;
architecture t of taken is
  signal n : integer := 5; signal q : integer := 0;
begin
  u : entity work.twice port map (d => n, q => q);
  process begin
    wait for 1 ns; report "q " & integer'image(q);
    n <= 9;
    wait for 1 ns; report "q " & integer'image(q);
    n <= 10; report "written n " & integer'image(n);
    wait for 1 ns; report "q " & integer'image(q);
    wait;
  end process;
end;


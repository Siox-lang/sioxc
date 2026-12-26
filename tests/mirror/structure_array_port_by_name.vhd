-- Ports wired one by one after the declaration are a port map: no delta cycle of their own.
entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;

entity plain is end;
architecture t of plain is
  signal a : integer := 10; signal y : integer := 0;
begin
  u : entity work.inc port map (a => a, y => y);
  process begin
    wait for 1 ns; report "settled " & integer'image(y);
    a <= 20;
    wait for 0 fs; report "w1 " & integer'image(y);
    wait for 0 fs; report "w2 " & integer'image(y);
    wait for 0 fs; report "w3 " & integer'image(y);
    wait for 0 fs; report "w4 " & integer'image(y);
    wait;
  end process;
end;

entity element is end;
architecture t of element is
  signal a : integer := 10; signal y : integer := 0;
begin
  st : for i in 0 to 0 generate
    u : entity work.inc port map (a => a, y => y);
  end generate;
  process begin
    wait for 1 ns; report "settled " & integer'image(y);
    a <= 20;
    wait for 0 fs; report "w1 " & integer'image(y);
    wait for 0 fs; report "w2 " & integer'image(y);
    wait for 0 fs; report "w3 " & integer'image(y);
    wait for 0 fs; report "w4 " & integer'image(y);
    wait;
  end process;
end;

entity row is port (a : in integer; y : out integer := 0); end;
architecture a of row is
  signal m : integer := 0;
begin
  st0 : entity work.inc port map (a => a, y => m);
  st1 : entity work.inc port map (a => m, y => y);
end;

entity indesign is end;
architecture t of indesign is
  signal a : integer := 10; signal y : integer := 0;
begin
  u : entity work.row port map (a => a, y => y);
  process begin
    wait for 1 ns; report "settled " & integer'image(y);
    a <= 20;
    wait for 0 fs; report "w1 " & integer'image(y);
    wait for 0 fs; report "w2 " & integer'image(y);
    wait for 0 fs; report "w3 " & integer'image(y);
    wait for 0 fs; report "w4 " & integer'image(y);
    wait;
  end process;
end;

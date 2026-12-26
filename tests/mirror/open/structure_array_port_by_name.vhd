-- OPEN: Element differs (see the .siox): Siox w2 11, w3 11, w4 21; NVC w2 21.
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

-- OPEN: the Siox twin does not build (see the .siox). NVC reports:
-- start 0 / d1 1 / d2 11 / w2 11 / w3 17 / -> ok
entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;

entity dbl is port (a : in integer; y : out integer := 0); end;
architecture a of dbl is begin y <= a * 2; end;

entity maybe is generic (K : integer); port (a : in integer; y : out integer := 0); end;
architecture a of maybe is begin
  g : if K > 0 generate
    signal m : integer := 0;
  begin
    s1 : entity work.dbl port map (a => a, y => m);
    s2 : entity work.inc port map (a => m, y => y);
  else generate
    y <= a;
  end generate;
end;

entity blocksignal is end;
architecture t of blocksignal is
  signal a : integer := 5; signal y : integer := 0;
begin
  u : entity work.maybe generic map (K => 1) port map (a => a, y => y);
  process begin
    report "start " & integer'image(y);
    wait for 0 fs; report "d1 " & integer'image(y);
    wait for 0 fs; report "d2 " & integer'image(y);
    a <= 8;
    wait for 0 fs; wait for 0 fs; report "w2 " & integer'image(y);
    wait for 0 fs; report "w3 " & integer'image(y);
    wait;
  end process;
end;

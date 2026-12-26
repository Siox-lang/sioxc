-- OPEN: Siox rejects its twin (two turns for 0..-1, see the .siox). NVC reports:
-- settled 10 / w1 10 / w2 10 / w3 20 / -> ok
entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;

entity chain is generic (N : integer); port (a : in integer; y : out integer := 0); end;
architecture a of chain is
  signal w : integer_vector(0 to N) := (others => 0);
begin
  w(0) <= a;
  g : for i in 0 to N - 1 generate
    s : entity work.inc port map (a => w(i), y => w(i + 1));
  end generate;
  y <= w(N);
end;

entity empty is end;
architecture t of empty is
  signal a : integer := 10; signal y : integer := 0;
begin
  u : entity work.chain generic map (N => 0) port map (a => a, y => y);
  process begin
    wait for 1 ns; report "settled " & integer'image(y);
    a <= 20;
    wait for 0 fs; report "w1 " & integer'image(y);
    wait for 0 fs; report "w2 " & integer'image(y);
    wait for 0 fs; report "w3 " & integer'image(y);
    wait;
  end process;
end;

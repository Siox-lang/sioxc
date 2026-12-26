-- What is a connection and what an assignment: a port has one actual. A further read of a
-- connected output, and a read of an input, is an assignment from that actual.
entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;

entity tapped is port (a : in integer; y : out integer := 0; tap : out integer := 0); end;
architecture a of tapped is
  signal m : integer := 0;
begin
  s1 : entity work.inc port map (a => a, y => m);
  s2 : entity work.inc port map (a => m, y => y);
  tap <= m;
end;

entity tap is end;
architecture t of tap is
  signal a : integer := 10; signal y : integer := 0; signal tap : integer := 0;
begin
  u : entity work.tapped port map (a => a, y => y, tap => tap);
  process begin
    wait for 1 ns; report "settled " & integer'image(y) & " " & integer'image(tap);
    a <= 20;
    wait for 0 fs; report "w1 " & integer'image(y) & " " & integer'image(tap);
    wait for 0 fs; report "w2 " & integer'image(y) & " " & integer'image(tap);
    wait for 0 fs; report "w3 " & integer'image(y) & " " & integer'image(tap);
    wait;
  end process;
end;

entity twice is port (a : in integer; y : out integer := 0; tap : out integer := 0); end;
architecture a of twice is begin
  s1 : entity work.inc port map (a => a, y => y);
  tap <= y;
end;

entity tworeads is end;
architecture t of tworeads is
  signal a : integer := 10; signal y : integer := 0; signal tap : integer := 0;
begin
  u : entity work.twice port map (a => a, y => y, tap => tap);
  process begin
    wait for 1 ns; report "settled " & integer'image(y) & " " & integer'image(tap);
    a <= 20;
    wait for 0 fs; report "w1 " & integer'image(y) & " " & integer'image(tap);
    wait for 0 fs; report "w2 " & integer'image(y) & " " & integer'image(tap);
    wait for 0 fs; report "w3 " & integer'image(y) & " " & integer'image(tap);
    wait;
  end process;
end;

entity input is port (a : in integer; y : out integer := 0; was : out integer := 0); end;
architecture a of input is begin
  s1 : entity work.inc port map (a => a, y => y);
  was <= a;
end;

entity inputread is end;
architecture t of inputread is
  signal a : integer := 10; signal y : integer := 0; signal was : integer := 0;
begin
  u : entity work.input port map (a => a, y => y, was => was);
  process begin
    wait for 1 ns; report "settled " & integer'image(y) & " " & integer'image(was);
    a <= 20;
    wait for 0 fs; report "w1 " & integer'image(y) & " " & integer'image(was);
    wait for 0 fs; report "w2 " & integer'image(y) & " " & integer'image(was);
    wait for 0 fs; report "w3 " & integer'image(y) & " " & integer'image(was);
    wait;
  end process;
end;

-- A signal declared in a generate block and connected to a port of an instance of that block.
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

entity driven is generic (K : integer); port (a : in integer; y : out integer := 0); end;
architecture a of driven is begin
  g : if K > 0 generate
    signal m : integer := 0;
  begin
    m <= a * 2;
    s2 : entity work.inc port map (a => m, y => y);
  else generate
    y <= a;
  end generate;
end;

entity blockassigned is end;
architecture t of blockassigned is
  signal a : integer := 5; signal y : integer := 0;
begin
  u : entity work.driven generic map (K => 1) port map (a => a, y => y);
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

entity chain is port (a : in integer; y : out integer := 0); end;
architecture a of chain is
  type ints is array (0 to 2) of integer;
  signal w : ints := (others => 0);
begin
  st : for k in 0 to 2 generate
    signal m : integer := 0;
  begin
    s1 : entity work.dbl port map (a => a, y => m);
    s2 : entity work.inc port map (a => m, y => w(k));
  end generate;
  y <= w(0) + w(1) + w(2);
end;

entity loopsignal is end;
architecture t of loopsignal is
  signal a : integer := 5; signal y : integer := 0;
begin
  u : entity work.chain port map (a => a, y => y);
  process begin
    wait for 1 ns; report "settled " & integer'image(y);
    a <= 6;
    wait for 0 fs; wait for 0 fs; wait for 0 fs; report "w3 " & integer'image(y);
    wait for 0 fs; report "w4 " & integer'image(y);
    wait;
  end process;
end;

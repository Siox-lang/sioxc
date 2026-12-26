-- Structure made in a loop or under a condition: for ... generate and
-- if ... generate; a chain of N instances through an array of signals;
-- assignments and processes made in a loop; a signal of a generate block.
entity inc is port (a : in integer; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;

entity dbl is port (a : in integer; y : out integer := 0); end;
architecture a of dbl is begin y <= a * 2; end;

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

entity mirror is port (a : in bit_vector(0 to 3); y : out bit_vector(0 to 3) := "0000"); end;
architecture a of mirror is begin
  g : for i in 0 to 3 generate y(i) <= a(3 - i); end generate;
end;

entity maybe is generic (EN : integer); port (a : in integer; y : out integer := 0); end;
architecture a of maybe is begin
  g : if EN > 0 generate
    s : entity work.inc port map (a => a, y => y);
  else generate
    y <= a;
  end generate;
end;

entity choice is generic (K : integer); port (a : in integer; y : out integer := 0); end;
architecture a of choice is
  signal m : integer := 0;
begin
  g : if K = 0 generate
    y <= a;
  elsif K = 1 generate
    s : entity work.inc port map (a => a, y => y);
  else generate
    s1 : entity work.dbl port map (a => a, y => m);
    s2 : entity work.inc port map (a => m, y => y);
  end generate;
end;

entity some is generic (N : integer); port (a : in integer; y : out integer := 0); end;
architecture a of some is
  signal w : integer_vector(0 to 4) := (others => 0);
begin
  w(0) <= a;
  g : for i in 0 to 3 generate
    h : if i < N generate
      s : entity work.inc port map (a => w(i), y => w(i + 1));
    else generate
      w(i + 1) <= w(i);
    end generate;
  end generate;
  y <= w(4);
end;

entity row is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of row is
  signal w : integer_vector(0 to 3) := (others => 0);
begin
  w(0) <= d;
  st : for k in 0 to 2 generate
    signal r : integer := 0;
  begin
    process (clk) begin if clk'event and clk = '1' then r <= w(k); end if; end process;
    w(k + 1) <= r + k;
  end generate;
  q <= w(3);
end;

entity down is port (a : in integer; y : out integer := 0); end;
architecture a of down is
  signal w : integer_vector(0 to 3) := (others => 0);
begin
  w(3) <= a;
  g : for i in 2 downto 0 generate
    s : entity work.dbl port map (a => w(i + 1), y => w(i));
  end generate;
  y <= w(0);
end;

entity chainofthree is end;
architecture t of chainofthree is
  signal a : integer := 10; signal y : integer := 0;
begin
  u : entity work.chain generic map (N => 3) port map (a => a, y => y);
  process begin
    report "start " & integer'image(y);
    wait for 0 fs; report "d1 " & integer'image(y);
    wait for 0 fs; report "d2 " & integer'image(y);
    wait for 0 fs; report "d3 " & integer'image(y);
    wait for 0 fs; report "d4 " & integer'image(y);
    wait for 0 fs; report "d5 " & integer'image(y);
    a <= 20;
    wait for 0 fs; wait for 0 fs; wait for 0 fs; wait for 0 fs; wait for 0 fs; report "w5 " & integer'image(y);
    wait for 0 fs; report "w6 " & integer'image(y);
    wait;
  end process;
end;

entity longandshort is end;
architecture t of longandshort is
  signal a : integer := 10; signal y1 : integer := 0; signal y4 : integer := 0;
begin
  u1 : entity work.chain generic map (N => 1) port map (a => a, y => y1);
  u4 : entity work.chain generic map (N => 4) port map (a => a, y => y4);
  process begin
    wait for 1 ns; report "settled " & integer'image(y1) & " " & integer'image(y4);
    a <= 20;
    wait for 0 fs; wait for 0 fs; wait for 0 fs; report "w3 " & integer'image(y1) & " " & integer'image(y4);
    wait for 0 fs; report "w4 " & integer'image(y1) & " " & integer'image(y4);
    wait for 0 fs; wait for 0 fs; report "w6 " & integer'image(y1) & " " & integer'image(y4);
    wait for 0 fs; report "w7 " & integer'image(y1) & " " & integer'image(y4);
    wait;
  end process;
end;

entity loopassign is end;
architecture t of loopassign is
  signal a : bit_vector(0 to 3) := "1000"; signal y : bit_vector(0 to 3) := "0000";
begin
  u : entity work.mirror port map (a => a, y => y);
  process begin
    report "start " & bit'image(y(0)) & " " & bit'image(y(1)) & " " & bit'image(y(2)) & " " & bit'image(y(3));
    wait for 0 fs; report "d1 " & bit'image(y(0)) & " " & bit'image(y(1)) & " " & bit'image(y(2)) & " " & bit'image(y(3));
    a(1) <= '1';
    wait for 0 fs; report "w1 " & bit'image(y(0)) & " " & bit'image(y(1)) & " " & bit'image(y(2)) & " " & bit'image(y(3));
    wait for 0 fs; report "w2 " & bit'image(y(0)) & " " & bit'image(y(1)) & " " & bit'image(y(2)) & " " & bit'image(y(3));
    wait;
  end process;
end;

entity ifbuilt is end;
architecture t of ifbuilt is
  signal a : integer := 5; signal \on\ : integer := 0; signal off : integer := 0;
begin
  u1 : entity work.maybe generic map (EN => 1) port map (a => a, y => \on\);
  u0 : entity work.maybe generic map (EN => 0) port map (a => a, y => off);
  process begin
    report "start " & integer'image(\on\) & " " & integer'image(off);
    wait for 0 fs; report "d1 " & integer'image(\on\) & " " & integer'image(off);
    a <= 8;
    wait for 0 fs; report "w1 " & integer'image(\on\) & " " & integer'image(off);
    wait for 0 fs; report "w2 " & integer'image(\on\) & " " & integer'image(off);
    wait;
  end process;
end;

entity threeways is end;
architecture t of threeways is
  signal a : integer := 5; signal y0 : integer := 0; signal y1 : integer := 0; signal y2 : integer := 0;
begin
  u0 : entity work.choice generic map (K => 0) port map (a => a, y => y0);
  u1 : entity work.choice generic map (K => 1) port map (a => a, y => y1);
  u2 : entity work.choice generic map (K => 2) port map (a => a, y => y2);
  process begin
    report "start " & integer'image(y0) & " " & integer'image(y1) & " " & integer'image(y2);
    wait for 0 fs; report "d1 " & integer'image(y0) & " " & integer'image(y1) & " " & integer'image(y2);
    wait for 0 fs; report "d2 " & integer'image(y0) & " " & integer'image(y1) & " " & integer'image(y2);
    a <= 8;
    wait for 0 fs; wait for 0 fs; report "w2 " & integer'image(y0) & " " & integer'image(y1) & " " & integer'image(y2);
    wait for 0 fs; report "w3 " & integer'image(y0) & " " & integer'image(y1) & " " & integer'image(y2);
    wait;
  end process;
end;

entity partbuilt is end;
architecture t of partbuilt is
  signal a : integer := 10; signal y0 : integer := 0; signal y2 : integer := 0; signal y4 : integer := 0;
begin
  u0 : entity work.some generic map (N => 0) port map (a => a, y => y0);
  u2 : entity work.some generic map (N => 2) port map (a => a, y => y2);
  u4 : entity work.some generic map (N => 4) port map (a => a, y => y4);
  process begin
    wait for 1 ns; report "settled " & integer'image(y0) & " " & integer'image(y2) & " " & integer'image(y4);
    a <= 20;
    wait for 0 fs; wait for 0 fs; wait for 0 fs; wait for 0 fs; wait for 0 fs; wait for 0 fs; report "w6 " & integer'image(y0) & " " & integer'image(y2) & " " & integer'image(y4);
    wait for 0 fs; report "w7 " & integer'image(y0) & " " & integer'image(y2) & " " & integer'image(y4);
    wait;
  end process;
end;

entity ownsignals is end;
architecture t of ownsignals is
  signal clk : bit := '0'; signal d : integer := 100; signal q : integer := 0;
begin
  u : entity work.row port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; report "before " & integer'image(q);
    clk <= '1'; wait for 1 ns; report "edge 1 " & integer'image(q);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 2 " & integer'image(q);
    clk <= '0'; wait for 1 ns; clk <= '1';
    wait for 0 fs; wait for 0 fs; report "edge 3, two deltas " & integer'image(q);
    wait for 0 fs; report "edge 3, three deltas " & integer'image(q);
    wait for 0 fs; report "edge 3, four deltas " & integer'image(q);
    wait;
  end process;
end;

entity countdown is end;
architecture t of countdown is
  signal a : integer := 1; signal y : integer := 0;
begin
  u : entity work.down port map (a => a, y => y);
  process begin
    wait for 1 ns; report "settled " & integer'image(y);
    a <= 3;
    wait for 0 fs; wait for 0 fs; wait for 0 fs; wait for 0 fs; wait for 0 fs; report "w5 " & integer'image(y);
    wait for 0 fs; report "w6 " & integer'image(y);
    wait;
  end process;
end;

entity inthetest is end;
architecture t of inthetest is
  signal w : integer_vector(0 to 3) := (1, 0, 0, 0);
begin
  g : for i in 0 to 2 generate
    s : entity work.dbl port map (a => w(i), y => w(i + 1));
  end generate;
  process begin
    report "start " & integer'image(w(1)) & " " & integer'image(w(2)) & " " & integer'image(w(3));
    wait for 0 fs; report "d1 " & integer'image(w(1)) & " " & integer'image(w(2)) & " " & integer'image(w(3));
    wait for 0 fs; report "d2 " & integer'image(w(1)) & " " & integer'image(w(2)) & " " & integer'image(w(3));
    wait for 0 fs; report "d3 " & integer'image(w(1)) & " " & integer'image(w(2)) & " " & integer'image(w(3));
    w(0) <= 5;
    wait for 0 fs; wait for 0 fs; wait for 0 fs; report "w3 " & integer'image(w(1)) & " " & integer'image(w(2)) & " " & integer'image(w(3));
    wait for 0 fs; report "w4 " & integer'image(w(1)) & " " & integer'image(w(2)) & " " & integer'image(w(3));
    wait;
  end process;
end;

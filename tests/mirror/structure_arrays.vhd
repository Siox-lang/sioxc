-- Arrays of instances and arrays of wires between them: a row of stages, a
-- ripple-carry adder of N one-bit cells, a shift chain of N registers, an
-- instance wired by hand, an instance nothing wires.
entity inc is port (a : in integer := 0; y : out integer := 0); end;
architecture a of inc is begin y <= a + 1; end;

entity plus is generic (K : integer); port (a : in integer; y : out integer := 0); end;
architecture a of plus is begin y <= a + K; end;

entity full is port (a : in bit; b : in bit; ci : in bit; s : out bit := '0'; co : out bit := '0'); end;
architecture a of full is begin s <= a xor b xor ci; co <= (a and b) or (ci and (a xor b)); end;

entity dff is port (clk : in bit; d : in bit; q : out bit := '0'); end;
architecture a of dff is begin
  process (clk) begin if clk'event and clk = '1' then q <= d; end if; end process;
end;

entity stages is port (a : in integer; y : out integer := 0; tap : out integer := 0); end;
architecture a of stages is
  signal w : integer_vector(0 to 3) := (others => 0);
begin
  w(0) <= a;
  stage : for i in 0 to 2 generate
    u : entity work.inc port map (a => w(i), y => w(i + 1));
  end generate;
  y <= w(3);
  tap <= w(2);
end;

entity byhand is port (a : in integer; y : out integer := 0); end;
architecture a of byhand is
  signal w : integer_vector(0 to 1) := (others => 0);
begin
  stage0 : entity work.inc port map (a => a, y => w(0));
  stage1 : entity work.inc port map (a => w(0), y => w(1));
  stage2 : entity work.inc port map (a => w(1), y => y);
end;

entity ripple is generic (N : integer);
  port (a : in bit_vector(0 to N - 1); b : in bit_vector(0 to N - 1); s : out bit_vector(0 to N - 1) := (others => '0'); cout : out bit := '0'); end;
architecture a of ripple is
  signal c : bit_vector(0 to N) := (others => '0');
begin
  c(0) <= '0';
  cell : for i in 0 to N - 1 generate
    u : entity work.full port map (a => a(i), b => b(i), ci => c(i), s => s(i), co => c(i + 1));
  end generate;
  cout <= c(N);
end;

entity shift is generic (N : integer); port (clk : in bit; d : in bit; q : out bit_vector(0 to N - 1) := (others => '0')); end;
architecture a of shift is
  signal w : bit_vector(0 to N) := (others => '0');
begin
  w(0) <= d;
  cell : for i in 0 to N - 1 generate
    u : entity work.dff port map (clk => clk, d => w(i), q => w(i + 1));
    q(i) <= w(i + 1);
  end generate;
end;

entity fan is port (a : in integer; ys : out integer_vector(0 to 2) := (others => 0)); end;
architecture a of fan is begin
  m : for i in 0 to 2 generate
    u : entity work.plus generic map (K => 3) port map (a => a * i, y => ys(i));
  end generate;
end;

entity spare is port (a : in integer; y : out integer := 0; idle : out integer := 0); end;
architecture a of spare is
  signal m : integer := 0; signal y2 : integer := 0;
begin
  stage0 : entity work.inc port map (a => a, y => m);
  stage1 : entity work.inc port map (a => m, y => y);
  stage2 : entity work.inc port map (a => open, y => y2);
  idle <= y2;
end;

entity inarow is end;
architecture t of inarow is
  signal a : integer := 10; signal y : integer := 0; signal tap : integer := 0;
begin
  u : entity work.stages port map (a => a, y => y, tap => tap);
  process begin
    wait for 1 ns; report "settled " & integer'image(y) & " " & integer'image(tap);
    a <= 20;
    wait for 0 fs; wait for 0 fs; wait for 0 fs; report "w3 " & integer'image(y) & " " & integer'image(tap);
    wait for 0 fs; report "w4 " & integer'image(y) & " " & integer'image(tap);
    wait for 0 fs; report "w5 " & integer'image(y) & " " & integer'image(tap);
    wait for 0 fs; report "w6 " & integer'image(y) & " " & integer'image(tap);
    wait;
  end process;
end;

entity handmade is end;
architecture t of handmade is
  signal a : integer := 10; signal y : integer := 0;
begin
  u : entity work.byhand port map (a => a, y => y);
  process begin
    report "start " & integer'image(y);
    wait for 0 fs; report "d1 " & integer'image(y);
    wait for 0 fs; report "d2 " & integer'image(y);
    wait for 0 fs; report "d3 " & integer'image(y);
    a <= 20;
    wait for 0 fs; wait for 0 fs; wait for 0 fs; report "w3 " & integer'image(y);
    wait for 0 fs; report "w4 " & integer'image(y);
    wait;
  end process;
end;

entity carry is end;
architecture t of carry is
  signal a : bit_vector(0 to 3) := "1111"; signal b : bit_vector(0 to 3) := "0000"; signal s : bit_vector(0 to 3) := "0000"; signal co : bit := '0';
begin
  u : entity work.ripple generic map (N => 4) port map (a => a, b => b, s => s, cout => co);
  process begin
    wait for 1 ns; report "15 + 0: " & bit'image(co) & " " & bit'image(s(3)) & " " & bit'image(s(2)) & " " & bit'image(s(1)) & " " & bit'image(s(0));
    b(0) <= '1';
    wait for 0 fs; report "w1 " & bit'image(co) & " " & bit'image(s(3)) & " " & bit'image(s(2)) & " " & bit'image(s(1)) & " " & bit'image(s(0));
    wait for 0 fs; report "w2 " & bit'image(co) & " " & bit'image(s(3)) & " " & bit'image(s(2)) & " " & bit'image(s(1)) & " " & bit'image(s(0));
    wait for 0 fs; report "w3 " & bit'image(co) & " " & bit'image(s(3)) & " " & bit'image(s(2)) & " " & bit'image(s(1)) & " " & bit'image(s(0));
    wait for 0 fs; report "w4 " & bit'image(co) & " " & bit'image(s(3)) & " " & bit'image(s(2)) & " " & bit'image(s(1)) & " " & bit'image(s(0));
    wait for 0 fs; report "w5 " & bit'image(co) & " " & bit'image(s(3)) & " " & bit'image(s(2)) & " " & bit'image(s(1)) & " " & bit'image(s(0));
    wait for 0 fs; report "w6 " & bit'image(co) & " " & bit'image(s(3)) & " " & bit'image(s(2)) & " " & bit'image(s(1)) & " " & bit'image(s(0));
    wait for 0 fs; report "w7 " & bit'image(co) & " " & bit'image(s(3)) & " " & bit'image(s(2)) & " " & bit'image(s(1)) & " " & bit'image(s(0));
    wait;
  end process;
end;

entity sizes is end;
architecture t of sizes is
  signal a2 : bit_vector(0 to 1) := "11"; signal b2 : bit_vector(0 to 1) := "10"; signal s2 : bit_vector(0 to 1) := "00"; signal c2 : bit := '0';
  signal a3 : bit_vector(0 to 2) := "101"; signal b3 : bit_vector(0 to 2) := "011"; signal s3 : bit_vector(0 to 2) := "000"; signal c3 : bit := '0';
begin
  u2 : entity work.ripple generic map (N => 2) port map (a => a2, b => b2, s => s2, cout => c2);
  u3 : entity work.ripple generic map (N => 3) port map (a => a3, b => b3, s => s3, cout => c3);
  process begin
    report "start " & bit'image(c2) & " " & bit'image(s2(1)) & " " & bit'image(s2(0)) & " and " & bit'image(c3) & " " & bit'image(s3(2)) & " " & bit'image(s3(1)) & " " & bit'image(s3(0));
    wait for 0 fs; report "d1 " & bit'image(c2) & " " & bit'image(s2(1)) & " " & bit'image(s2(0)) & " and " & bit'image(c3) & " " & bit'image(s3(2)) & " " & bit'image(s3(1)) & " " & bit'image(s3(0));
    wait for 1 ns; report "settled " & bit'image(c2) & " " & bit'image(s2(1)) & " " & bit'image(s2(0)) & " and " & bit'image(c3) & " " & bit'image(s3(2)) & " " & bit'image(s3(1)) & " " & bit'image(s3(0));
    wait;
  end process;
end;

entity shifted is end;
architecture t of shifted is
  signal clk : bit := '0'; signal d : bit := '1'; signal q : bit_vector(0 to 2) := "000";
begin
  u : entity work.shift generic map (N => 3) port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 1 " & bit'image(q(0)) & " " & bit'image(q(1)) & " " & bit'image(q(2));
    d <= '0'; clk <= '0'; wait for 1 ns; clk <= '1';
    wait for 0 fs; wait for 0 fs; report "edge 2, two deltas " & bit'image(q(0)) & " " & bit'image(q(1)) & " " & bit'image(q(2));
    wait for 0 fs; report "edge 2, three deltas " & bit'image(q(0)) & " " & bit'image(q(1)) & " " & bit'image(q(2));
    wait for 1 ns; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 3 " & bit'image(q(0)) & " " & bit'image(q(1)) & " " & bit'image(q(2));
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 4 " & bit'image(q(0)) & " " & bit'image(q(1)) & " " & bit'image(q(2));
    wait;
  end process;
end;

entity fannedout is end;
architecture t of fannedout is
  signal a : integer := 1; signal ys : integer_vector(0 to 2) := (0, 0, 0);
begin
  u : entity work.fan port map (a => a, ys => ys);
  process begin
    wait for 1 ns; report "settled " & integer'image(ys(0)) & " " & integer'image(ys(1)) & " " & integer'image(ys(2));
    a <= 10;
    wait for 0 fs; wait for 0 fs; report "w2 " & integer'image(ys(0)) & " " & integer'image(ys(1)) & " " & integer'image(ys(2));
    wait for 0 fs; report "w3 " & integer'image(ys(0)) & " " & integer'image(ys(1)) & " " & integer'image(ys(2));
    wait;
  end process;
end;

entity unwired is end;
architecture t of unwired is
  signal a : integer := 10; signal y : integer := 0; signal idle : integer := 0;
begin
  u : entity work.spare port map (a => a, y => y, idle => idle);
  process begin
    report "start " & integer'image(y) & " " & integer'image(idle);
    wait for 0 fs; report "d1 " & integer'image(y) & " " & integer'image(idle);
    wait for 0 fs; report "d2 " & integer'image(y) & " " & integer'image(idle);
    wait for 1 ns; report "settled " & integer'image(y) & " " & integer'image(idle);
    wait;
  end process;
end;

-- Entity parameters against VHDL generics: a width, a constant, a flag, a
-- type; two instances with different values; a generic handed on to an
-- instance inside, used for a start value, an array length, a derived width.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity add is generic (W : integer); port (a : in unsigned(W - 1 downto 0); y : out unsigned(W - 1 downto 0)); end;
architecture a of add is begin y <= a + 1; end;

entity scale is generic (K : integer); port (a : in integer; y : out integer := 0); end;
architecture a of scale is begin y <= a * K; end;

entity outer is generic (N : integer); port (a : in integer; y : out integer := 0); end;
architecture a of outer is
  signal m : integer := 0;
begin
  s : entity work.scale generic map (K => N * 2) port map (a => a, y => m);
  y <= m + N;
end;

entity mix is generic (LO : integer; HI : integer); port (a : in integer; y : out integer := 0); end;
architecture a of mix is begin y <= a * HI + LO; end;

entity from is generic (START : integer); port (clk : in bit; n : out integer := 0); end;
architecture a of from is
  signal r : integer := START;
begin
  process (clk) begin if clk'event and clk = '1' then r <= r + 1; end if; end process;
  n <= r;
end;

entity pol is generic (INV : boolean; IDLE : bit); port (en : in bit; a : in bit; y : out bit := '0'); end;
architecture a of pol is begin
  y <= IDLE when en = '0' else not a when INV else a;
end;

entity pass is generic (type T); port (a : in T; y : out T); end;
architecture a of pass is begin y <= a; end;

entity last is generic (N : integer); port (xs : in integer_vector(0 to N - 1); y : out integer := 0; len : out integer := 0); end;
architecture a of last is begin y <= xs(N - 1); len <= xs'length; end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity twice is generic (W : integer); port (a : in unsigned(W - 1 downto 0); y : out unsigned(W * 2 - 1 downto 0)); end;
architecture a of twice is begin y <= a & a; end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity widths is end;
architecture t of widths is
  signal a4 : unsigned(3 downto 0) := to_unsigned(14, 4); signal y4 : unsigned(3 downto 0) := to_unsigned(0, 4);
  signal a8 : unsigned(7 downto 0) := to_unsigned(14, 8); signal y8 : unsigned(7 downto 0) := to_unsigned(0, 8);
begin
  u4 : entity work.add generic map (W => 4) port map (a => a4, y => y4);
  u8 : entity work.add generic map (W => 8) port map (a => a8, y => y8);
  process begin
    wait for 1 ns; report "settled " & integer'image(to_integer(y4)) & " " & integer'image(to_integer(y8));
    a4 <= to_unsigned(15, 4); a8 <= to_unsigned(15, 8); report "written " & integer'image(to_integer(y4)) & " " & integer'image(to_integer(y8));
    wait for 0 fs; report "w1 " & integer'image(to_integer(y4)) & " " & integer'image(to_integer(y8));
    wait for 0 fs; report "w2 " & integer'image(to_integer(y4)) & " " & integer'image(to_integer(y8));
    a8 <= to_unsigned(255, 8);
    wait for 0 fs; wait for 0 fs; report "at the top " & integer'image(to_integer(y4)) & " " & integer'image(to_integer(y8));
    wait;
  end process;
end;

entity factors is end;
architecture t of factors is
  signal a : integer := 2; signal y3 : integer := 0; signal y5 : integer := 0;
begin
  u3 : entity work.scale generic map (K => 3) port map (a => a, y => y3);
  u5 : entity work.scale generic map (5) port map (a => a, y => y5);
  process begin
    report "start " & integer'image(y3) & " " & integer'image(y5);
    wait for 0 fs; report "d1 " & integer'image(y3) & " " & integer'image(y5);
    a <= 7;
    wait for 0 fs; report "w1 " & integer'image(y3) & " " & integer'image(y5);
    wait for 0 fs; report "w2 " & integer'image(y3) & " " & integer'image(y5);
    wait;
  end process;
end;

entity handedon is end;
architecture t of handedon is
  signal a : integer := 1; signal y2 : integer := 0; signal y5 : integer := 0;
begin
  u2 : entity work.outer generic map (N => 2) port map (a => a, y => y2);
  u5 : entity work.outer generic map (N => 5) port map (a => a, y => y5);
  process begin
    report "start " & integer'image(y2) & " " & integer'image(y5);
    wait for 0 fs; report "d1 " & integer'image(y2) & " " & integer'image(y5);
    wait for 0 fs; report "d2 " & integer'image(y2) & " " & integer'image(y5);
    a <= 10;
    wait for 0 fs; wait for 0 fs; report "w2 " & integer'image(y2) & " " & integer'image(y5);
    wait for 0 fs; report "w3 " & integer'image(y2) & " " & integer'image(y5);
    wait;
  end process;
end;

entity twoparams is end;
architecture t of twoparams is
  signal a : integer := 2; signal y1 : integer := 0; signal y2 : integer := 0; signal y3 : integer := 0;
begin
  u1 : entity work.mix generic map (LO => 3, HI => 10) port map (a => a, y => y1);
  u2 : entity work.mix generic map (HI => 10, LO => 3) port map (a => a, y => y2);
  u3 : entity work.mix generic map (10, 3) port map (a => a, y => y3);
  process begin
    wait for 1 ns; report "named " & integer'image(y1) & " swapped " & integer'image(y2) & " by position " & integer'image(y3);
    wait;
  end process;
end;

entity startvalue is end;
architecture t of startvalue is
  signal clk : bit := '0'; signal n7 : integer := 0; signal n40 : integer := 0;
begin
  u7 : entity work.from generic map (START => 7) port map (clk => clk, n => n7);
  u40 : entity work.from generic map (START => 40) port map (clk => clk, n => n40);
  process begin
    report "start " & integer'image(n7) & " " & integer'image(n40);
    wait for 0 fs; report "d1 " & integer'image(n7) & " " & integer'image(n40);
    wait for 1 ns; clk <= '1';
    wait for 0 fs; wait for 0 fs; report "edge, two deltas " & integer'image(n7) & " " & integer'image(n40);
    wait for 0 fs; report "edge, three deltas " & integer'image(n7) & " " & integer'image(n40);
    wait;
  end process;
end;

entity flags is end;
architecture t of flags is
  signal en : bit := '0'; signal a : bit := '1'; signal y1 : bit := '0'; signal y2 : bit := '0';
begin
  u1 : entity work.pol generic map (INV => true, IDLE => '1') port map (en => en, a => a, y => y1);
  u2 : entity work.pol generic map (INV => false, IDLE => '0') port map (en => en, a => a, y => y2);
  process begin
    report "start " & bit'image(y1) & " " & bit'image(y2);
    wait for 0 fs; report "idle " & bit'image(y1) & " " & bit'image(y2);
    en <= '1';
    wait for 0 fs; wait for 0 fs; report "enabled " & bit'image(y1) & " " & bit'image(y2);
    a <= '0';
    wait for 0 fs; wait for 0 fs; report "a low " & bit'image(y1) & " " & bit'image(y2);
    wait;
  end process;
end;

entity kinds is end;
architecture t of kinds is
  subtype small is integer range 0 to 99;
  signal a : small := 2; signal y : small := 0; signal b : bit := '1'; signal z : bit := '0';
begin
  u1 : entity work.pass generic map (T => small) port map (a => a, y => y);
  u2 : entity work.pass generic map (T => bit) port map (a => b, y => z);
  process begin
    report "start " & integer'image(y) & " " & bit'image(z);
    wait for 0 fs; report "d1 " & integer'image(y) & " " & bit'image(z);
    a <= 9; b <= '0';
    wait for 0 fs; report "w1 " & integer'image(y) & " " & bit'image(z);
    wait for 0 fs; report "w2 " & integer'image(y) & " " & bit'image(z);
    wait;
  end process;
end;

entity lengths is end;
architecture t of lengths is
  signal xs : integer_vector(0 to 1) := (1, 2); signal ys : integer_vector(0 to 3) := (10, 20, 30, 40);
  signal a : integer := 0; signal la : integer := 0; signal b : integer := 0; signal lb : integer := 0;
begin
  u2 : entity work.last generic map (N => 2) port map (xs => xs, y => a, len => la);
  u4 : entity work.last generic map (N => 4) port map (xs => ys, y => b, len => lb);
  process begin
    wait for 1 ns; report "last " & integer'image(a) & " of " & integer'image(la) & ", last " & integer'image(b) & " of " & integer'image(lb);
    ys(3) <= 44; ys(0) <= 11;
    wait for 0 fs; wait for 0 fs; report "last " & integer'image(a) & " of " & integer'image(la) & ", last " & integer'image(b) & " of " & integer'image(lb);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity derived is end;
architecture t of derived is
  signal a : unsigned(3 downto 0) := x"A"; signal y : unsigned(7 downto 0) := x"00";
  signal b : unsigned(1 downto 0) := "10"; signal z : unsigned(3 downto 0) := x"0";
begin
  u1 : entity work.twice generic map (W => 4) port map (a => a, y => y);
  u2 : entity work.twice generic map (W => 2) port map (a => b, y => z);
  process begin
    wait for 1 ns; report integer'image(to_integer(y)) & " " & integer'image(to_integer(z));
    wait;
  end process;
end;

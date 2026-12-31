-- Logic of `unsigned` before a register whose clock comes late in every way it can:
-- `a` and `b` change one and two delta cycles after `d`.
entity buf is port (i : in bit; o : out bit := '0'); end;
architecture a of buf is begin o <= i; end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity plain is port (clk : in bit; en : in bit; d : in unsigned(7 downto 0); q : out unsigned(7 downto 0) := x"00"); end;
architecture a of plain is
  signal a : unsigned(7 downto 0) := x"01"; signal b : unsigned(7 downto 0) := x"02"; signal r : unsigned(7 downto 0) := x"00";
begin
  a <= d + 1;
  b <= a + a;
  process (clk) begin if clk'event and clk = '1' then r <= b; end if; end process;
  q <= r xor to_unsigned(1, 8);
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity gated is port (clk : in bit; en : in bit; d : in unsigned(7 downto 0); q : out unsigned(7 downto 0) := x"00"); end;
architecture a of gated is
  signal a : unsigned(7 downto 0) := x"01"; signal b : unsigned(7 downto 0) := x"02"; signal r : unsigned(7 downto 0) := x"00";
  signal g : bit := '0';
begin
  a <= d + 1;
  b <= a + a;
  g <= clk and en; process (g) begin if g'event and g = '1' then r <= b; end if; end process;
  q <= r xor to_unsigned(1, 8);
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity divided is port (clk : in bit; en : in bit; d : in unsigned(7 downto 0); q : out unsigned(7 downto 0) := x"00"); end;
architecture a of divided is
  signal a : unsigned(7 downto 0) := x"01"; signal b : unsigned(7 downto 0) := x"02"; signal r : unsigned(7 downto 0) := x"00";
  signal g : bit := '0';
begin
  a <= d + 1;
  b <= a + a;
  process (clk) begin if clk'event and clk = '1' then g <= not g; end if; end process; process (g) begin if g'event and g = '1' then r <= b; end if; end process;
  q <= r xor to_unsigned(1, 8);
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity buffered is port (clk : in bit; en : in bit; d : in unsigned(7 downto 0); q : out unsigned(7 downto 0) := x"00"); end;
architecture a of buffered is
  signal a : unsigned(7 downto 0) := x"01"; signal b : unsigned(7 downto 0) := x"02"; signal r : unsigned(7 downto 0) := x"00";
  signal h : bit := '0'; signal g : bit := '0';
begin
  a <= d + 1;
  b <= a + a;
  x : entity work.buf port map (i => clk, o => h); y : entity work.buf port map (i => h, o => g); process (g) begin if g'event and g = '1' then r <= b; end if; end process;
  q <= r xor to_unsigned(1, 8);
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity crossing is port (clk : in bit; en : in bit; d : in unsigned(7 downto 0); q : out unsigned(7 downto 0) := x"00"); end;
architecture a of crossing is
  signal a : unsigned(7 downto 0) := x"01"; signal b : unsigned(7 downto 0) := x"02"; signal r : unsigned(7 downto 0) := x"00";
  signal s : unsigned(7 downto 0) := x"00"; signal t : unsigned(7 downto 0) := x"01";
begin
  a <= d + 1;
  b <= a + a;
  process (clk) begin if clk'event and clk = '1' then s <= b; end if; end process; t <= s + 1; process (en) begin if en'event and en = '1' then r <= t; end if; end process;
  q <= r xor to_unsigned(1, 8);
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity transparent is port (clk : in bit; en : in bit; d : in unsigned(7 downto 0); q : out unsigned(7 downto 0) := x"00"); end;
architecture a of transparent is
  signal a : unsigned(7 downto 0) := x"01"; signal b : unsigned(7 downto 0) := x"02"; signal r : unsigned(7 downto 0) := x"00";
begin
  a <= d + 1;
  b <= a + a;
  process (clk, b) begin if clk = '1' then r <= b; end if; end process;
  q <= r xor to_unsigned(1, 8);
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity plaintogether is end;
architecture t of plaintogether is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.plain port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    d <= to_unsigned(10, 8); clk <= '1';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    d <= to_unsigned(20, 8); clk <= '1';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity gatedtogether is end;
architecture t of gatedtogether is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.gated port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    d <= to_unsigned(10, 8); clk <= '1';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    d <= to_unsigned(20, 8); clk <= '1';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity dividedtogether is end;
architecture t of dividedtogether is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.divided port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    d <= to_unsigned(10, 8); clk <= '1';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    d <= to_unsigned(20, 8); clk <= '1';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity bufferedtogether is end;
architecture t of bufferedtogether is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.buffered port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    d <= to_unsigned(10, 8); clk <= '1';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    d <= to_unsigned(20, 8); clk <= '1';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity crossingtogether is end;
architecture t of crossingtogether is
  signal clk : bit := '0'; signal en : bit := '0'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.crossing port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    d <= to_unsigned(10, 8); clk <= '1'; en <= '1';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    clk <= '0'; en <= '0';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    d <= to_unsigned(20, 8); clk <= '1'; en <= '1';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    clk <= '0'; en <= '0';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity transparenttogether is end;
architecture t of transparenttogether is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.transparent port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    d <= to_unsigned(10, 8); clk <= '1';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    d <= to_unsigned(20, 8); clk <= '1';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity plainafter is end;
architecture t of plainafter is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.plain port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    d <= to_unsigned(10, 8);
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    d <= to_unsigned(20, 8);
    wait for 0 ns;
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    d <= to_unsigned(30, 8);
    wait for 0 ns;
    wait for 0 ns;
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "5: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity gatedafter is end;
architecture t of gatedafter is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.gated port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    d <= to_unsigned(10, 8);
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    d <= to_unsigned(20, 8);
    wait for 0 ns;
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    d <= to_unsigned(30, 8);
    wait for 0 ns;
    wait for 0 ns;
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "5: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity dividedafter is end;
architecture t of dividedafter is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.divided port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    d <= to_unsigned(10, 8);
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    d <= to_unsigned(20, 8);
    wait for 0 ns;
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    d <= to_unsigned(30, 8);
    wait for 0 ns;
    wait for 0 ns;
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "5: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity bufferedafter is end;
architecture t of bufferedafter is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.buffered port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    d <= to_unsigned(10, 8);
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    d <= to_unsigned(20, 8);
    wait for 0 ns;
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    d <= to_unsigned(30, 8);
    wait for 0 ns;
    wait for 0 ns;
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "5: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity crossingafter is end;
architecture t of crossingafter is
  signal clk : bit := '0'; signal en : bit := '0'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.crossing port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    d <= to_unsigned(10, 8);
    wait for 0 ns;
    clk <= '1'; en <= '1';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    clk <= '0'; en <= '0';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    d <= to_unsigned(20, 8);
    wait for 0 ns;
    wait for 0 ns;
    clk <= '1'; en <= '1';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    clk <= '0'; en <= '0';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    d <= to_unsigned(30, 8);
    wait for 0 ns;
    wait for 0 ns;
    wait for 0 ns;
    clk <= '1'; en <= '1';
    wait for 1 ns; report "5: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity transparentafter is end;
architecture t of transparentafter is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.transparent port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    d <= to_unsigned(10, 8);
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    d <= to_unsigned(20, 8);
    wait for 0 ns;
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    clk <= '0';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    d <= to_unsigned(30, 8);
    wait for 0 ns;
    wait for 0 ns;
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "5: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity plainboth is end;
architecture t of plainboth is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.plain port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    en <= '0'; d <= to_unsigned(10, 8); clk <= '0';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    d <= to_unsigned(11, 8); en <= '1'; clk <= '1';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    en <= '0'; clk <= '0';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    d <= to_unsigned(12, 8); en <= '1';
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    en <= '0'; clk <= '0';
    wait for 1 ns; report "5: " & integer'image(to_integer(q));
    d <= to_unsigned(13, 8); clk <= '1';
    wait for 0 ns;
    en <= '1';
    wait for 1 ns; report "6: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity gatedboth is end;
architecture t of gatedboth is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.gated port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    en <= '0'; d <= to_unsigned(10, 8); clk <= '0';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    d <= to_unsigned(11, 8); en <= '1'; clk <= '1';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    en <= '0'; clk <= '0';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    d <= to_unsigned(12, 8); en <= '1';
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    en <= '0'; clk <= '0';
    wait for 1 ns; report "5: " & integer'image(to_integer(q));
    d <= to_unsigned(13, 8); clk <= '1';
    wait for 0 ns;
    en <= '1';
    wait for 1 ns; report "6: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity dividedboth is end;
architecture t of dividedboth is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.divided port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    en <= '0'; d <= to_unsigned(10, 8); clk <= '0';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    d <= to_unsigned(11, 8); en <= '1'; clk <= '1';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    en <= '0'; clk <= '0';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    d <= to_unsigned(12, 8); en <= '1';
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    en <= '0'; clk <= '0';
    wait for 1 ns; report "5: " & integer'image(to_integer(q));
    d <= to_unsigned(13, 8); clk <= '1';
    wait for 0 ns;
    en <= '1';
    wait for 1 ns; report "6: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity bufferedboth is end;
architecture t of bufferedboth is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.buffered port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    en <= '0'; d <= to_unsigned(10, 8); clk <= '0';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    d <= to_unsigned(11, 8); en <= '1'; clk <= '1';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    en <= '0'; clk <= '0';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    d <= to_unsigned(12, 8); en <= '1';
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    en <= '0'; clk <= '0';
    wait for 1 ns; report "5: " & integer'image(to_integer(q));
    d <= to_unsigned(13, 8); clk <= '1';
    wait for 0 ns;
    en <= '1';
    wait for 1 ns; report "6: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity crossingboth is end;
architecture t of crossingboth is
  signal clk : bit := '0'; signal en : bit := '0'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.crossing port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    en <= '0'; d <= to_unsigned(10, 8); clk <= '0';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    d <= to_unsigned(11, 8); en <= '1'; clk <= '1';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    en <= '0'; clk <= '0';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    d <= to_unsigned(12, 8); en <= '1';
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    en <= '0'; clk <= '0';
    wait for 1 ns; report "5: " & integer'image(to_integer(q));
    d <= to_unsigned(13, 8); clk <= '1';
    wait for 0 ns;
    en <= '1';
    wait for 1 ns; report "6: " & integer'image(to_integer(q));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity transparentboth is end;
architecture t of transparentboth is
  signal clk : bit := '0'; signal en : bit := '1'; signal d : unsigned(7 downto 0) := x"00"; signal q : unsigned(7 downto 0) := x"00";
begin
  u : entity work.transparent port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns;
    en <= '0'; d <= to_unsigned(10, 8); clk <= '0';
    wait for 1 ns; report "1: " & integer'image(to_integer(q));
    d <= to_unsigned(11, 8); en <= '1'; clk <= '1';
    wait for 1 ns; report "2: " & integer'image(to_integer(q));
    en <= '0'; clk <= '0';
    wait for 1 ns; report "3: " & integer'image(to_integer(q));
    d <= to_unsigned(12, 8); en <= '1';
    wait for 0 ns;
    clk <= '1';
    wait for 1 ns; report "4: " & integer'image(to_integer(q));
    en <= '0'; clk <= '0';
    wait for 1 ns; report "5: " & integer'image(to_integer(q));
    d <= to_unsigned(13, 8); clk <= '1';
    wait for 0 ns;
    en <= '1';
    wait for 1 ns; report "6: " & integer'image(to_integer(q));
    wait;
  end process;
end;

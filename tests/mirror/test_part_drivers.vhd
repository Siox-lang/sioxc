-- A process drives the parts of a vector that it assigns, and no other: two
-- sources of one element resolve, whatever the sources are.

library ieee; use ieee.std_logic_1164.all;
entity outp is port (i : in std_logic; o : out std_logic); end;
architecture a of outp is begin o <= i; end;

library ieee; use ieee.std_logic_1164.all;
entity pad is port (i : in std_logic; io : inout std_logic; seen : out std_logic); end;
architecture a of pad is begin io <= i; seen <= io; end;

library ieee; use ieee.std_logic_1164.all;
entity twooutputs is end;
architecture t of twooutputs is
  signal b : std_logic_vector(0 to 3); signal i : std_logic := '1'; signal j : std_logic := '0';
begin
  p : entity work.outp port map (i => i, o => b(1));
  q : entity work.outp port map (i => j, o => b(1));
  process begin b(2) <= '0'; wait for 1 ns; report "b " & to_string(b); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity outputandwrite is end;
architecture t of outputandwrite is
  signal b : std_logic_vector(0 to 3); signal i : std_logic := '1';
begin
  p : entity work.outp port map (i => i, o => b(1));
  process begin
    wait for 1 ns; report "b " & to_string(b);
    b(1) <= '0'; wait for 1 ns; report "b " & to_string(b);
    b(1) <= 'Z'; wait for 1 ns; report "b " & to_string(b);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity inoutandwrite is end;
architecture t of inoutandwrite is
  signal b : std_logic_vector(0 to 3); signal i : std_logic := '1'; signal seen : std_logic;
begin
  p : entity work.pad port map (i => i, io => b(1), seen => seen);
  process begin
    b(2) <= '0'; wait for 1 ns; report "b " & to_string(b) & " seen " & std_logic'image(seen);
    b(1) <= '0'; wait for 1 ns; report "b " & to_string(b) & " seen " & std_logic'image(seen);
    b(1) <= 'Z'; wait for 1 ns; report "b " & to_string(b) & " seen " & std_logic'image(seen);
    i <= 'Z'; wait for 1 ns; report "b " & to_string(b) & " seen " & std_logic'image(seen);
    b(1) <= '0'; wait for 1 ns; report "b " & to_string(b) & " seen " & std_logic'image(seen);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity inoutapart is end;
architecture t of inoutapart is
  signal b : std_logic_vector(0 to 3); signal i : std_logic := '1'; signal seen : std_logic;
begin
  p : entity work.pad port map (i => i, io => b(1), seen => seen);
  process begin b(2) <= '0'; wait for 1 ns; report "b " & to_string(b) & " seen " & std_logic'image(seen); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity twoprocesses is end;
architecture t of twoprocesses is
  signal b : std_logic_vector(0 to 3);
begin
  process begin b(1) <= '0'; wait; end process;
  process begin b(1) <= '1'; b(3) <= '1'; wait for 1 ns; report "b " & to_string(b); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity runtimeindex is end;
architecture t of runtimeindex is
  signal b : std_logic_vector(0 to 3); signal k : integer := 1;
begin
  process begin b(1) <= '0'; wait; end process;
  process begin b(k) <= '1'; wait for 1 ns; report "b " & to_string(b); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity wholeandpart is end;
architecture t of wholeandpart is
  signal b : std_logic_vector(0 to 3);
begin
  process begin b <= "0000"; wait; end process;
  process begin b(1) <= '1'; wait for 1 ns; report "b " & to_string(b); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity slices is end;
architecture t of slices is
  signal u : unsigned(7 downto 0);
begin
  process begin u(7 downto 3) <= "00000"; wait; end process;
  process begin u(4 downto 0) <= "11111"; wait for 1 ns; report "u " & to_string(u); u(4 downto 3) <= "ZZ"; wait for 1 ns; report "u " & integer'image(to_integer(u)); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity concurrent is end;
architecture t of concurrent is
  signal u : unsigned(7 downto 0);
begin
  u(7 downto 4) <= "0011"; u(4 downto 0) <= "00100";
  process begin wait for 1 ns; report "u " & to_string(u); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity rounds is end;
architecture t of rounds is
  signal b : std_logic_vector(0 to 3);
begin
  g : for k in 0 to 3 generate b(k) <= '1'; end generate;
  process begin b(2) <= '0'; wait for 1 ns; report "b " & to_string(b); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity started is end;
architecture t of started is
  signal b : std_logic_vector(0 to 3) := "0101";
begin
  process begin wait for 1 ns; b(0) <= '1'; wait; end process;
  process begin report "b " & to_string(b); wait for 2 ns; report "b " & to_string(b); b(0) <= '1'; b(1) <= '0'; wait for 1 ns; report "b " & to_string(b); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity separate is end;
architecture t of separate is
  signal b : std_logic_vector(0 to 3);
begin
  process begin b(0) <= '0'; b(1) <= '1'; wait; end process;
  process begin b(2 to 3) <= "10"; wait for 1 ns; report "b " & to_string(b); wait; end process;
end;

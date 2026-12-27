-- The twin of logic_test_drivers.siox: a testbench is a driver of its own signals.
library ieee; use ieee.std_logic_1164.all;
entity buf is port (a : in std_logic; y : out std_logic); end;
architecture x of buf is begin y <= a; end;

library ieee; use ieee.std_logic_1164.all;
entity tri is port (d, en : in std_logic; y : out std_logic); end;
architecture x of tri is begin y <= d when en = '1' else 'Z'; end;

library ieee; use ieee.std_logic_1164.all;
entity twotestprocesses is end;
architecture t of twotestprocesses is
  signal w : std_logic := 'Z';
begin
  one : process begin w <= 'Z'; wait for 1 ns; w <= '1'; wait for 2 ns; w <= 'Z'; wait; end process;
  two : process begin w <= 'Z'; wait for 2 ns; w <= '0'; wait for 2 ns; w <= 'L'; wait; end process;
  watch : process begin
    report "at start " & std_logic'image(w);
    wait for 1500 ps; report "one drives: " & std_logic'image(w);
    wait for 1 ns; report "both drive: " & std_logic'image(w);
    wait for 1 ns; report "two drives: " & std_logic'image(w);
    wait for 1 ns; report "weakly: " & std_logic'image(w);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity testpullup is end;
architecture t of testpullup is
  signal d : std_logic := '0'; signal en : std_logic := '0'; signal w : std_logic := 'Z';
begin
  u : entity work.tri port map (d => d, en => en, y => w);
  w <= 'H';
  process begin
    report "at start " & std_logic'image(w);
    wait for 0 fs; report "a delta later " & std_logic'image(w);
    wait for 1 ns; report "released: " & std_logic'image(w);
    en <= '1'; wait for 1 ns; report "driven low: " & std_logic'image(w);
    d <= '1'; wait for 1 ns; report "driven high: " & std_logic'image(w);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity processandoutput is end;
architecture t of processandoutput is
  signal a : std_logic := 'Z'; signal w : std_logic := 'Z';
begin
  u : entity work.buf port map (a => a, y => w);
  drive : process begin w <= 'Z'; wait for 2 ns; w <= '0'; wait for 2 ns; w <= 'Z'; wait; end process;
  watch : process begin
    wait for 1 ns; report "released " & std_logic'image(w);
    a <= '1'; wait for 2 ns; report "output '1' against the process's '0': " & std_logic'image(w);
    a <= 'Z'; wait for 1 ns; report "the process's '0' alone: " & std_logic'image(w);
    wait for 1 ns; report "released " & std_logic'image(w);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity trivector is port (d: in unsigned(3 downto 0); en: in std_logic; y: out unsigned(3 downto 0)); end;
architecture a of trivector is begin y <= d when en = '1' else "ZZZZ"; end;

library ieee; use ieee.std_logic_1164.all;
entity twoassignments is end;
architecture t of twoassignments is
  signal a : std_logic := '0'; signal w : std_logic := 'Z';
begin
  w <= 'H';
  w <= a;
  process begin
    report "at start " & std_logic'image(w);
    wait for 0 fs; report "a delta later " & std_logic'image(w);
    a <= 'Z'; wait for 0 fs; wait for 0 fs; report "released " & std_logic'image(w);
    a <= '1'; wait for 1 ns; report "high " & std_logic'image(w);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity vectordrivers is end;
architecture t of vectordrivers is
  signal d : unsigned(3 downto 0) := "1010"; signal en : std_logic := '0'; signal bus_s : unsigned(3 downto 0) := "ZZZZ";
  function low(v : unsigned(3 downto 0)) return std_logic is begin return v(0); end;
  function str(v : unsigned) return string is variable s : string(1 to v'length); variable k : integer := 1; begin
    for i in v'range loop s(k) := std_logic'image(v(i))(2); k := k + 1; end loop; return s; end;
  function els(v : unsigned(3 downto 0)) return string is begin
    return std_logic'image(v(3)) & " " & std_logic'image(v(2)) & " " & std_logic'image(v(1)) & " " & std_logic'image(v(0)); end;
begin
  u : entity work.trivector port map (d => d, en => en, y => bus_s);
  drive : process begin wait for 2 ns; bus_s <= "0011"; wait for 2 ns; bus_s <= "ZZZZ"; wait; end process;
  watch : process begin
    wait for 1 ns; report "nobody " & els(bus_s);
    en <= '1'; wait for 1 ns; report "instance " & els(bus_s) & " " & std_logic'image(low(bus_s));
    wait for 1 ns; report "both " & els(bus_s);
    en <= '0'; wait for 1 ns; report "process " & els(bus_s);
    wait for 1 ns; report "released " & els(bus_s);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity legacyandprocess is end;
architecture t of legacyandprocess is
  signal w : std_logic := 'Z';
begin
  other : process begin wait for 2 ns; w <= '0'; wait for 2 ns; w <= 'Z'; wait; end process;
  process begin
    wait for 1 ns; report "start " & std_logic'image(w);
    w <= '1'; wait for 500 ps; report "one " & std_logic'image(w);
    wait for 1 ns; report "both " & std_logic'image(w);
    w <= 'Z'; wait for 500 ps; report "other " & std_logic'image(w);
    wait for 2 ns; report "none " & std_logic'image(w);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity events is end;
architecture t of events is
  signal w : std_logic := 'Z';
begin
  a : process begin wait for 1 ns; w <= '1'; wait for 2 ns; w <= 'Z'; wait; end process;
  b : process begin wait for 2 ns; w <= '0'; wait for 2 ns; w <= 'Z'; wait; end process;
  process begin for i in 0 to 3 loop wait on w; report integer'image(i) &  " at " & integer'image(now / 1 fs) & " w " & std_logic'image(w); end loop; wait; end process;
end;

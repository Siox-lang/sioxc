-- The twin of waits_plain_write_pending.siox: a plain write to a signal that its
-- process also writes with a delay.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity inner is port (a : in integer; y : out integer := 0); end;
architecture x of inner is begin y <= a + 1; end;

entity plainlater is end;
architecture t of plainlater is
  signal x : integer := 0;
begin
  writer : process begin x <= 1 after 5 ns; wait for 1 ns; x <= 7; wait; end process;
  reader : process begin for i in 0 to 2 loop wait on x for 6 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " x " & integer'image(x); end loop; wait; end process;
end;

entity plainsamestep is end;
architecture t of plainsamestep is
  signal x : integer := 0;
begin
  writer : process begin x <= 1 after 5 ns; x <= 7; wait; end process;
  reader : process begin for i in 0 to 2 loop wait on x for 6 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " x " & integer'image(x); end loop; wait; end process;
end;

entity plainthendelayed is end;
architecture t of plainthendelayed is
  signal x : integer := 0;
begin
  writer : process begin wait for 1 ns; x <= 7; x <= 1 after 5 ns; wait; end process;
  reader : process begin for i in 0 to 2 loop wait on x for 6 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " x " & integer'image(x); end loop; wait; end process;
end;

entity zerodelaylater is end;
architecture t of zerodelaylater is
  signal x : integer := 0;
begin
  writer : process begin x <= 1 after 5 ns; wait for 1 ns; x <= 7 after 0 fs; wait; end process;
  reader : process begin for i in 0 to 2 loop wait on x for 6 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " x " & integer'image(x); end loop; wait; end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity plainelement is end;
architecture t of plainelement is
  signal v : unsigned(3 downto 0) := "0000";
begin
  writer : process begin v <= "1111" after 5 ns; wait for 1 ns; v(0) <= '0'; wait for 1 ns; v(3) <= '1'; wait; end process;
  reader : process begin for i in 0 to 3 loop wait on v for 6 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " v " & std_logic'image(v(3)) & std_logic'image(v(2)) & std_logic'image(v(1)) & std_logic'image(v(0)); end loop; wait; end process;
end;

entity readback is end;
architecture t of readback is
  signal x : integer := 0;
begin
  writer : process begin
    x <= 1 after 5 ns; wait for 1 ns; x <= 7; report "right after " & integer'image(x);
    wait for 0 fs; report "a delta on " & integer'image(x);
    x <= 8; x <= 9; report "twice " & integer'image(x); wait for 0 fs; report "then " & integer'image(x);
    wait;
  end process;
  reader : process begin for i in 0 to 3 loop wait on x for 6 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " x " & integer'image(x); end loop; wait; end process;
end;

entity equalvalues is end;
architecture t of equalvalues is
  signal x : integer := 0; signal y : integer := 0;
begin
  writer : process begin x <= 1 after 5 ns; wait for 1 ns; x <= 1; y <= 7; y <= 7 after 5 ns; wait; end process;
  rx : process begin for i in 0 to 2 loop wait on x for 6 ns; report "x " & integer'image(i) & " at " & integer'image(now / 1 fs) & " is " & integer'image(x); end loop; wait; end process;
  ry : process begin for i in 0 to 2 loop wait on y for 6 ns; report "y " & integer'image(i) & " at " & integer'image(now / 1 fs) & " is " & integer'image(y); end loop; wait; end process;
end;

entity designinput is end;
architecture t of designinput is
  signal a : integer := 0; signal y : integer := 0;
begin
  dut : entity work.inner port map (a => a, y => y);
  writer : process begin a <= 1 after 5 ns; wait for 1 ns; a <= 7; wait for 1 ns; a <= 3; a <= 4 after 2 ns; wait; end process;
  reader : process begin for i in 0 to 3 loop wait on y for 6 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " y " & integer'image(y); end loop; wait; end process;
end;

entity pulseinonestep is end;
architecture t of pulseinonestep is
  signal x : integer := 0;
begin
  writer : process begin for i in 0 to 1 loop x <= 1; x <= 0 after 2 ns; wait for 5 ns; report "round " & integer'image(i) & " x " & integer'image(x); end loop; wait; end process;
  reader : process begin for i in 0 to 1 loop wait on x for 6 ns; report integer'image(i) & " at " & integer'image(now / 1 fs) & " x " & integer'image(x); end loop; wait; end process;
end;

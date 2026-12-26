-- OPEN: 'last_value of an input of a design, read before the input changed for the first
-- time, when the testbench declares the connected signal with a value. Siox reads the
-- start value of the type (0, '0'), NVC the declared value (5, '1'). See the .siox file.

entity was is port (d : in integer; t : in bit; seen : out integer := 0); end;
architecture x of was is begin
  process (t) begin if t'event then seen <= d'last_value; end if; end process;
end;

entity wasbit is port (d : in bit; t : in bit; seen : out bit := '0'); end;
architecture x of wasbit is begin
  process (t) begin if t'event then seen <= d'last_value; end if; end process;
end;

entity integerinput is end;
architecture t of integerinput is
  signal x : integer := 5; signal t : bit := '0'; signal seen : integer := 0;
begin
  u : entity work.was port map (d => x, t => t, seen => seen);
  process begin
    wait for 1 ns; t <= '1';
    wait for 1 ns; report "never changed: seen " & integer'image(seen);
    x <= 6; wait for 1 ns; t <= '0';
    wait for 1 ns; report "changed once: seen " & integer'image(seen);
    wait;
  end process;
end;

entity bitinput is end;
architecture t of bitinput is
  signal x : bit := '1'; signal t : bit := '0'; signal seen : bit := '0';
begin
  u : entity work.wasbit port map (d => x, t => t, seen => seen);
  process begin
    wait for 1 ns; t <= '1';
    wait for 1 ns; report "never changed: seen " & bit'image(seen);
    wait;
  end process;
end;

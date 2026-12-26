-- OPEN: a concurrent assignment that reads only 'last_value of a signal. Siox runs it at
-- every change of x, NVC only at time zero. See the .siox file.

entity oldfollows is end;
architecture t of oldfollows is
  signal x : integer := 5; signal prev : integer := 0;
begin
  prev <= x'last_value;
  process begin
    wait for 1 ns; report "at first prev " & integer'image(prev);
    x <= 6; wait for 1 ns; report "x 6 prev " & integer'image(prev);
    x <= 7; wait for 1 ns; report "x 7 prev " & integer'image(prev);
    x <= 8; wait for 1 ns; report "x 8 prev " & integer'image(prev);
    wait;
  end process;
end;

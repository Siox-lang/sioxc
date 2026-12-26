-- The twin of waits_negative_after.siox: delayed writes whose delay is computed.

entity negativedelay is end;
architecture t of negativedelay is
  signal x : integer := 0;
begin
  writer : process
    variable a : time := 3 ns; variable b : time := 1 ns;
  begin
    wait for 1 ns; report "before";
    x <= 1 after b - a; report "after";
    wait;
  end process;
  reader : process begin wait on x for 7 ns; report "at " & integer'image(now / 1 fs) & " x " & integer'image(x); wait; end process;
end;

entity computedwait is end;
architecture t of computedwait is
  signal x : integer := 0;
begin
  writer : process
    variable a : time := 3 ns; variable b : time := 1 ns;
  begin
    wait for 1 ns;
    x <= 1 after a - a;
    wait on x; report "at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    x <= 2 after a - b;
    wait on x; report "at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait;
  end process;
end;

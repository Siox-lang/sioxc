-- OPEN: a process that still waits when nothing more can happen.
-- VHDL: the simulation ends when no event is left; a process that waits for
-- a condition or an event that never comes is no error (NVC: every test ok).
-- Siox: reports the same lines, then fails the test: "await condition has no
-- future event for process N block M" (every test failed).

entity nevermet is end;
architecture t of nevermet is
  signal x : integer := 0;
begin
  writer : process begin wait for 2 ns; x <= 1; wait for 0 fs; x <= 0; wait; end process;
  waiter : process begin
    wait until x = 1; report "woken at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait until x = 2; report "this is not reached";
    wait;
  end process;
end;

entity noevent is end;
architecture t of noevent is
  signal x : integer := 0;
begin
  writer : process begin wait for 2 ns; x <= 1; wait; end process;
  waiter : process begin
    wait on x; report "woken at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait on x; report "this is not reached";
    wait;
  end process;
end;

entity onlyvariable is end;
architecture t of onlyvariable is
  signal tick : integer := 0;
begin
  stuck : process
    variable v : integer := 1;
  begin
    report "before the wait v " & integer'image(v);
    wait until v = 1; report "this is not reached";
    wait;
  end process;
  other : process begin wait for 2 ns; tick <= 1; wait for 2 ns; report "other ends at " & integer'image(now / 1 fs) & " tick " & integer'image(tick); wait; end process;
end;

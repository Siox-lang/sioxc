-- OPEN: how a test with a free-running clock ends.
-- VHDL: `clk <= not clk after 5 ns;` goes on for ever; the simulation ends
-- only by `std.env.finish` or `std.env.stop` (or a stop time).
-- Siox: the test ends, ok, when its processes have ended; the clock in the
-- background does not keep it alive.
-- EndsItself: Siox "at 12000000 clk '0'", ok. NVC reports the same line and
--   then runs until the harness stops it after 30 s: failed.
-- EndsByFinish: the lines of the test agree, both ok; Siox adds the line
--   "finish at 25000000 fs", NVC the note "FINISH called".
-- EndsByStop: the line of the test agrees, both ok; Siox adds no line, NVC
--   the note "STOP called".
-- The last two are differences of what is printed only; they stand here
-- because they keep a free-running clock out of the pairs that must be SAME.

entity endsitself is end;
architecture t of endsitself is
  signal clk : bit := '0';
begin
  clk <= not clk after 5 ns;
  reader : process begin wait for 12 ns; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk); wait; end process;
end;

entity endsbyfinish is end;
architecture t of endsbyfinish is
  signal clk : bit := '0';
begin
  clk <= not clk after 5 ns;
  reader : process begin
    report "at start clk " & bit'image(clk);
    wait for 5 ns; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " event " & boolean'image(clk'event);
    wait for 5 ns; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " event " & boolean'image(clk'event);
    wait for 2 ns; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk) & " event " & boolean'image(clk'event);
    wait until clk'event and clk = '1'; report "rise at " & integer'image(now / 1 fs);
    wait until clk'event and clk = '1'; report "rise at " & integer'image(now / 1 fs);
    std.env.finish;
    wait;
  end process;
end;

entity endsbystop is end;
architecture t of endsbystop is
  signal clk : bit := '0';
begin
  clk <= not clk after 5 ns;
  reader : process begin wait for 12 ns; report "at " & integer'image(now / 1 fs) & " clk " & bit'image(clk); std.env.stop; wait; end process;
end;

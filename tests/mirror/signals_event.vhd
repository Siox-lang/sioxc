-- Events and old values: 'event in the delta cycle of a change and after it, a write of
-- the same value, two writes in one delta cycle, 'last_value of a bit, an integer and an
-- enumeration at the change, a delta later, a time later and after a second change, and
-- what the initial evaluation at time zero gives.
package signals_event_p is type mode is (idle, run, stop); end;

entity events is port (x : in integer; n : out integer := 0); end;
architecture x of events is begin
  process (x) begin if x'event then n <= n + 1; end if; end process;
end;

entity eventinitsdelta is end;
architecture t of eventinitsdelta is
  signal x : integer := 0;
begin
  process begin
    report "start event " & boolean'image(x'event);
    wait for 1 ns; x <= 3; report "written event " & boolean'image(x'event);
    wait for 0 fs; report "delta 1 event " & boolean'image(x'event) & " x " & integer'image(x);
    wait for 0 fs; report "delta 2 event " & boolean'image(x'event) & " x " & integer'image(x);
    wait for 1 ns; report "later event " & boolean'image(x'event);
    wait;
  end process;
  process begin
    wait on x; report "watcher woke at " & integer'image(now / 1 fs) & " event " & boolean'image(x'event);
    wait for 0 fs; report "watcher a delta later event " & boolean'image(x'event);
    wait;
  end process;
end;

entity samevalue is end;
architecture t of samevalue is
  signal x : integer := 4; signal n : integer := 0;
begin
  e : entity work.events port map (x => x, n => n);
  process begin
    wait for 1 ns; x <= 4;
    wait for 0 fs; report "same value: event " & boolean'image(x'event) & " n " & integer'image(n);
    wait for 2 ns; x <= 5;
    wait for 0 fs; report "other value: event " & boolean'image(x'event);
    wait for 1 ns; report "settled n " & integer'image(n);
    wait;
  end process;
  process begin
    wait on x for 2 ns; report "first wait ended at " & integer'image(now / 1 fs) & " event " & boolean'image(x'event);
    wait on x for 2 ns; report "second wait ended at " & integer'image(now / 1 fs) & " event " & boolean'image(x'event);
    wait;
  end process;
end;

entity twowrites is end;
architecture t of twowrites is
  signal x : integer := 1; signal n : integer := 0;
begin
  e : entity work.events port map (x => x, n => n);
  process begin
    wait for 1 ns; x <= 2; x <= 3;
    wait for 0 fs; report "2 then 3: x " & integer'image(x) & " event " & boolean'image(x'event) & " old " & integer'image(x'last_value);
    wait for 1 ns; report "counted " & integer'image(n);
    x <= 7; x <= 3;
    wait for 0 fs; report "7 then 3: x " & integer'image(x) & " event " & boolean'image(x'event) & " old " & integer'image(x'last_value);
    wait for 1 ns; report "counted " & integer'image(n);
    wait;
  end process;
end;

entity oldofbit is end;
architecture t of oldofbit is
  signal b : bit := '1';
begin
  process begin
    report "start b " & bit'image(b) & " old " & bit'image(b'last_value);
    wait for 1 ns; b <= '0'; report "written b " & bit'image(b) & " old " & bit'image(b'last_value);
    wait for 0 fs; report "at the change b " & bit'image(b) & " old " & bit'image(b'last_value) & " event " & boolean'image(b'event);
    wait for 0 fs; report "a delta later b " & bit'image(b) & " old " & bit'image(b'last_value) & " event " & boolean'image(b'event);
    wait for 1 ns; report "a time later b " & bit'image(b) & " old " & bit'image(b'last_value);
    b <= '1';
    wait for 0 fs; report "second change b " & bit'image(b) & " old " & bit'image(b'last_value);
    wait for 1 ns; b <= '1';
    wait for 1 ns; report "after a write of the same b " & bit'image(b) & " old " & bit'image(b'last_value);
    wait;
  end process;
end;

entity oldofinteger is end;
architecture t of oldofinteger is
  signal x : integer := 10;
begin
  process begin
    report "start x " & integer'image(x) & " old " & integer'image(x'last_value);
    wait for 1 ns; x <= 20;
    wait for 0 fs; x <= 30; report "first change x " & integer'image(x) & " old " & integer'image(x'last_value);
    wait for 0 fs; report "second change x " & integer'image(x) & " old " & integer'image(x'last_value);
    wait for 0 fs; report "a delta later x " & integer'image(x) & " old " & integer'image(x'last_value);
    wait for 1 ns; report "a time later x " & integer'image(x) & " old " & integer'image(x'last_value);
    wait;
  end process;
end;

use work.signals_event_p.all;
entity oldofenum is end;
architecture t of oldofenum is
  signal s : mode := stop;
begin
  process begin
    report "start s " & mode'image(s) & " old " & mode'image(s'last_value);
    wait for 1 ns; s <= idle;
    wait for 0 fs; report "at the change s " & mode'image(s) & " old " & mode'image(s'last_value) & " event " & boolean'image(s'event);
    wait for 0 fs; report "a delta later s " & mode'image(s) & " old " & mode'image(s'last_value) & " event " & boolean'image(s'event);
    wait for 1 ns; s <= run;
    wait for 1 ns; report "after the second s " & mode'image(s) & " old " & mode'image(s'last_value);
    s <= run;
    wait for 1 ns; report "after a write of the same s " & mode'image(s) & " old " & mode'image(s'last_value);
    wait;
  end process;
end;

entity plus is port (a : in integer; y : out integer := 0); end;
architecture x of plus is begin y <= a + 1; end;

entity eventatzero is end;
architecture t of eventatzero is
  signal a : integer := 4; signal y : integer := 0;
  impure function show return string is begin
    return " a event " & boolean'image(a'event) & " y event " & boolean'image(y'event)
      & " y " & integer'image(y) & " old " & integer'image(y'last_value);
  end;
begin
  u : entity work.plus port map (a => a, y => y);
  process begin
    report "start" & show;
    wait for 0 fs; report "delta 1" & show;
    wait for 0 fs; report "delta 2" & show;
    wait;
  end process;
  process begin wait on y; report "y changed at " & integer'image(now / 1 fs) & " to " & integer'image(y); wait; end process;
end;

entity dir is port (x : in integer; ups : out integer := 0; downs : out integer := 0); end;
architecture x of dir is begin
  process (x) begin
    if x'event then
      if x > x'last_value then ups <= ups + 1; else downs <= downs + 1; end if;
    end if;
  end process;
end;

entity seenbyall is end;
architecture t of seenbyall is
  signal x : integer := 5; signal ups : integer := 0; signal downs : integer := 0;
  impure function show return string is begin
    return " x " & integer'image(x) & " old " & integer'image(x'last_value)
      & " ups " & integer'image(ups) & " downs " & integer'image(downs);
  end;
begin
  u : entity work.dir port map (x => x, ups => ups, downs => downs);
  process begin wait for 1 ns; x <= 8; wait for 1 ns; x <= 2; wait for 1 ns; x <= 3; x <= 9; wait for 1 ns; x <= 9; wait; end process;
  one : process begin
    wait on x; report "one:" & show;
    wait on x; report "one:" & show;
    wait on x; report "one:" & show;
    wait;
  end process;
  two : process begin
    wait on x; wait for 0 fs; report "two, a delta later: ups " & integer'image(ups) & " downs " & integer'image(downs);
    wait for 4 ns; report "at the end: ups " & integer'image(ups) & " downs " & integer'image(downs);
    wait;
  end process;
end;

entity flag is port (q : in integer; changed : out boolean := false); end;
architecture x of flag is begin changed <= q'event; end;

entity eventasvalue is end;
architecture t of eventasvalue is
  signal q : integer := 0; signal changed : boolean := false;
begin
  u : entity work.flag port map (q => q, changed => changed);
  process begin
    report "start " & boolean'image(changed);
    wait for 1 ns; report "after 1ns " & boolean'image(changed);
    q <= 1;
    wait for 0 fs; report "delta 1 " & boolean'image(changed);
    wait for 0 fs; report "delta 2 " & boolean'image(changed);
    wait for 0 fs; report "delta 3 " & boolean'image(changed);
    wait for 1 ns; report "later " & boolean'image(changed);
    wait;
  end process;
end;

entity eitherevent is end;
architecture t of eitherevent is
  signal a : bit := '0'; signal b : bit := '0';
  impure function show return string is begin
    return "woke at " & integer'image(now / 1 fs) & " a " & bit'image(a) & " " & boolean'image(a'event)
      & " b " & bit'image(b) & " " & boolean'image(b'event);
  end;
begin
  process begin wait for 1 ns; b <= '1'; wait for 1 ns; a <= '1'; wait for 1 ns; a <= '0'; b <= '0'; wait for 1 ns; a <= '1'; wait; end process;
  process begin
    wait on a, b; report show;
    wait on a, b; report show;
    wait on a, b; report show;
    wait on a, b; report show;
    wait;
  end process;
end;

-- Several processes of one test: a process that reads the signal it wrote,
-- a process that ends, loops with and without a wait, events handed from
-- process to process, the statements of a test outside any process, a wait
-- inside a function.

entity ownsignal is end;
architecture t of ownsignal is
  signal x : integer := 1; signal copy : integer := 0;
begin
  writer : process begin
    x <= 5; report "written 5, reads " & integer'image(x);
    x <= x + 1; report "written x + 1, reads " & integer'image(x);
    wait for 0 fs; report "after a delta reads " & integer'image(x);
    x <= x + 1; x <= x + 1; report "two more writes, reads " & integer'image(x);
    wait for 1 ns; report "after 1ns reads " & integer'image(x) & " copy " & integer'image(copy);
    wait;
  end process;
  reader : process begin wait on x; copy <= x; wait; end process;
end;

entity endsearly is end;
architecture t of endsearly is
  signal x : integer := 0;
begin
  short : process begin wait for 1 ns; x <= 1; wait for 1 ns; x <= x + 10; wait; end process;
  long : process
    variable y : integer := 0;
  begin
    for i in 0 to 3 loop wait for 1 ns; y := y + 1; report "at " & integer'image(now / 1 fs) & " x " & integer'image(x) & " y " & integer'image(y); end loop;
    wait;
  end process;
end;

entity loopnowait is end;
architecture t of loopnowait is
  signal x : integer := 0; signal sum : integer := 0;
begin
  looper : process begin
    wait for 1 ns;
    for i in 1 to 10 loop x <= x + i; end loop;
    report "after the loop at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait for 0 fs; report "a delta later x " & integer'image(x) & " sum " & integer'image(sum);
    wait for 0 fs; report "two later sum " & integer'image(sum);
    wait;
  end process;
  adder : process begin for i in 0 to 0 loop wait on x; sum <= sum + x; end loop; wait; end process;
end;

entity loopwithwait is end;
architecture t of loopwithwait is
  signal x : integer := 0; signal events : integer := 0;
begin
  looper : process begin
    wait for 1 ns;
    for i in 1 to 10 loop x <= x + i; wait for 0 fs; end loop;
    report "after the loop at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait for 0 fs; report "a delta later events " & integer'image(events);
    wait;
  end process;
  counter : process begin for i in 1 to 10 loop wait on x; events <= events + 1; end loop; wait; end process;
end;

entity variableorsignal is end;
architecture t of variableorsignal is
  signal s : integer := 0; signal got : integer := 0;
begin
  alone : process
    variable v : integer := 0;
  begin
    wait for 1 ns;
    v := v + 1; v := v + 1; report "variable reads " & integer'image(v);
    s <= s + 1; s <= s + 1; report "signal reads " & integer'image(s);
    wait for 1 ns; report "later variable " & integer'image(v) & " signal " & integer'image(s) & " got " & integer'image(got);
    wait;
  end process;
  second : process begin wait for 1500 ps; got <= s; wait; end process;
end;

entity relay is end;
architecture t of relay is
  signal a : integer := 0; signal b : integer := 0; signal c : integer := 0;
begin
  first : process begin wait for 1 ns; a <= 1; wait; end process;
  second : process begin wait on a; b <= a + 1; wait; end process;
  third : process begin wait on b; c <= b + 1; wait; end process;
  watch : process begin
    wait for 1 ns;
    for i in 0 to 4 loop report "delta " & integer'image(i) & " a " & integer'image(a) & " b " & integer'image(b) & " c " & integer'image(c); wait for 0 fs; end loop;
    report "still at " & integer'image(now / 1 fs);
    wait;
  end process;
end;

entity pingpong is end;
architecture t of pingpong is
  signal ping : integer := 0; signal pong : integer := 0;
begin
  left : process begin
    for i in 1 to 3 loop wait for 1 ns; ping <= i; wait until pong = i; report "pong " & integer'image(pong) & " at " & integer'image(now / 1 fs); end loop;
    wait;
  end process;
  right : process begin
    for i in 1 to 3 loop wait on ping; wait for 250 ps; pong <= ping; end loop;
    wait;
  end process;
end;

entity outside is end;
architecture t of outside is
  signal x : integer := 0; signal y : integer := 0;
begin
  process begin
    x <= 3;
    report "outside reads x " & integer'image(x) & " y " & integer'image(y);
    wait for 1 ns;
    report "outside at " & integer'image(now / 1 fs) & " x " & integer'image(x) & " y " & integer'image(y);
    x <= 4;
    wait for 1 ns;
    report "outside at " & integer'image(now / 1 fs) & " x " & integer'image(x) & " y " & integer'image(y);
    wait;
  end process;
  inside : process begin wait on x; y <= x * 2; wait on x; y <= x * 2; wait; end process;
end;

entity concurrent is end;
architecture t of concurrent is
  signal x : integer := 1; signal y : integer := 0; signal z : integer := 0;
begin
  y <= x + 1;
  z <= y * 2;
  process begin
    report "start x " & integer'image(x) & " y " & integer'image(y) & " z " & integer'image(z);
    wait for 0 fs; report "one delta y " & integer'image(y) & " z " & integer'image(z);
    wait for 0 fs; report "two deltas y " & integer'image(y) & " z " & integer'image(z);
    wait for 1 ns; x <= 10; report "written x, y " & integer'image(y) & " z " & integer'image(z);
    wait for 0 fs; report "one delta x " & integer'image(x) & " y " & integer'image(y) & " z " & integer'image(z);
    wait for 0 fs; report "two deltas y " & integer'image(y) & " z " & integer'image(z);
    wait for 0 fs; report "three deltas y " & integer'image(y) & " z " & integer'image(z);
    wait;
  end process;
end;

entity waitinfunction is end;
architecture t of waitinfunction is
  procedure pause (n : integer) is begin for i in 1 to n loop wait for 1 ns; end loop; end;
  signal x : integer := 0;
begin
  one : process begin pause(3); x <= 1; pause(2); x <= 2; wait; end process;
  two : process begin
    pause(1); report "at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    pause(2); report "at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait for 0 fs; report "a delta later x " & integer'image(x);
    pause(2); report "at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    pause(1); report "at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait;
  end process;
end;

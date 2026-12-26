-- `wait for`: zero time, processes that wake at the same time and what each
-- sees of the others' writes, a wait that ends on a clock edge, chains of
-- zero-time waits.

entity zerowait is end;
architecture t of zerowait is
  signal x : integer := 1;
begin
  writer : process begin x <= 2; wait for 0 fs; x <= 3; wait; end process;
  reader : process begin
    report "start x " & integer'image(x) & " at " & integer'image(now / 1 fs);
    wait for 0 fs; report "one delta x " & integer'image(x) & " at " & integer'image(now / 1 fs);
    wait for 0 fs; report "two deltas x " & integer'image(x) & " at " & integer'image(now / 1 fs);
    wait for 0 fs; report "three deltas x " & integer'image(x) & " at " & integer'image(now / 1 fs);
    wait;
  end process;
end;

entity samewake is end;
architecture t of samewake is
  signal a : integer := 1; signal b : integer := 2; signal c : integer := 3;
begin
  pa : process variable r : integer := 0; begin wait for 2 ns; a <= b + c; r := b * 10 + c; wait for 1 ns; report "pa read " & integer'image(r); wait; end process;
  pb : process variable r : integer := 0; begin wait for 2 ns; b <= a + c; r := a * 10 + c; wait for 2 ns; report "pb read " & integer'image(r); wait; end process;
  pc : process variable r : integer := 0; begin wait for 2 ns; c <= a + b; r := a * 10 + b; wait for 3 ns; report "pc read " & integer'image(r); wait; end process;
  watch : process begin
    wait for 2 ns; report "at 2ns a " & integer'image(a) & " b " & integer'image(b) & " c " & integer'image(c);
    wait for 0 fs; report "a delta later a " & integer'image(a) & " b " & integer'image(b) & " c " & integer'image(c);
    wait;
  end process;
end;

entity swap is end;
architecture t of swap is
  signal p : integer := 10; signal q : integer := 20;
begin
  left : process begin for i in 0 to 2 loop wait for 1 ns; p <= q; end loop; wait; end process;
  right : process begin for i in 0 to 2 loop wait for 1 ns; q <= p; end loop; wait; end process;
  watch : process begin
    wait for 1 ns; report "at 1ns p " & integer'image(p) & " q " & integer'image(q);
    wait for 0 fs; report "a delta later p " & integer'image(p) & " q " & integer'image(q);
    wait for 1 ns; report "at 2ns p " & integer'image(p) & " q " & integer'image(q);
    wait for 0 fs; report "a delta later p " & integer'image(p) & " q " & integer'image(q);
    wait for 2 ns; report "at 4ns p " & integer'image(p) & " q " & integer'image(q);
    wait;
  end process;
end;

entity sumofwaits is end;
architecture t of sumofwaits is
  signal x : integer := 0;
begin
  one : process begin wait for 3 ns; x <= 7; wait; end process;
  parts : process begin
    wait for 1 ns; wait for 1500 ps; wait for 500000 fs;
    report "parts at " & integer'image(now / 1 fs) & " x " & integer'image(x);
    wait for 0 fs; report "parts a delta later x " & integer'image(x);
    wait;
  end process;
end;

entity ontheedge is end;
architecture t of ontheedge is
  signal clk : bit := '0'; signal n : integer := 0;
begin
  gen : process begin for i in 0 to 3 loop wait for 5 ns; clk <= not clk; end loop; wait; end process;
  count : process begin for i in 0 to 1 loop wait until clk = '1'; n <= n + 1; end loop; wait; end process;
  reader : process begin
    wait for 5 ns; report "at 5ns clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 0 fs; report "delta 1 clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 0 fs; report "delta 2 clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 5 ns; report "at 10ns clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 0 fs; report "delta 1 clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 5 ns; report "at 15ns clk " & bit'image(clk) & " n " & integer'image(n);
    wait for 0 fs; wait for 0 fs; report "delta 2 clk " & bit'image(clk) & " n " & integer'image(n);
    wait;
  end process;
end;

entity deltachain is end;
architecture t of deltachain is
  signal s0 : integer := 0; signal s1 : integer := 0; signal s2 : integer := 0; signal s3 : integer := 0;
begin
  s1 <= s0; s2 <= s1; s3 <= s2;
  process begin
    wait for 1 ns; s0 <= 9;
    for i in 0 to 4 loop
      wait for 0 fs; report "delta " & integer'image(i + 1) & " at " & integer'image(now / 1 fs) & ": " & integer'image(s0) & " " & integer'image(s1) & " " & integer'image(s2) & " " & integer'image(s3);
    end loop;
    wait;
  end process;
end;

entity manydeltas is end;
architecture t of manydeltas is
  signal k : integer := 0;
begin
  count : process begin wait for 2 ns; for i in 0 to 99 loop k <= k + 1; wait for 0 fs; end loop; report "counted " & integer'image(k) & " at " & integer'image(now / 1 fs); wait; end process;
  other : process begin
    wait for 2 ns; report "other at " & integer'image(now / 1 fs) & " k " & integer'image(k);
    for i in 0 to 49 loop wait for 0 fs; end loop;
    report "fifty deltas on k " & integer'image(k) & " at " & integer'image(now / 1 fs);
    wait for 1 fs; report "1fs on k " & integer'image(k) & " at " & integer'image(now / 1 fs);
    wait;
  end process;
end;

entity bytime is end;
architecture t of bytime is
  signal s : integer := 0; signal f : integer := 0; signal m : integer := 0;
begin
  slow : process begin wait for 3 ns; s <= f + m + 100; report "slow at " & integer'image(now / 1 fs) & " f " & integer'image(f) & " m " & integer'image(m); wait; end process;
  fast : process begin wait for 1 ns; f <= s + m + 1; report "fast at " & integer'image(now / 1 fs) & " s " & integer'image(s) & " m " & integer'image(m); wait for 2001 ps; report "fast again at " & integer'image(now / 1 fs) & " s " & integer'image(s) & " m " & integer'image(m); wait; end process;
  mid : process begin wait for 2 ns; m <= s + f + 10; report "mid at " & integer'image(now / 1 fs) & " s " & integer'image(s) & " f " & integer'image(f); wait for 1002 ps; report "mid again at " & integer'image(now / 1 fs) & " s " & integer'image(s) & " f " & integer'image(f); wait; end process;
end;

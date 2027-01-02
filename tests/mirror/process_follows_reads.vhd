-- A process of a test without `await` follows what it reads, as one of an
-- entity does and as `process (all)`. What it reads under an event does
-- not wake it.

entity follows is end;
architecture t of follows is
  type three is array (0 to 2) of integer;
  signal b, c, e, held, sum : integer := 0;
  signal a : three := (0, 0, 0);
begin
  add : process (all) begin c <= b + 1; end process;
  copy : process (b) begin if b'event then e <= b; held <= c; end if; end process;
  total : process (all) variable t : integer; begin t := 0; for i in 0 to 2 loop t := t + a(i); end loop; sum <= t; end process;
  show : process (all) begin report "b " & integer'image(b); end process;
  drive : process begin
    wait for 1 ns; b <= 5; a(1) <= 3;
    wait for 1 ns; report "c " & integer'image(c) & " e " & integer'image(e) & " held " & integer'image(held) & " sum " & integer'image(sum);
    b <= 6; a <= (1, 2, 3);
    wait for 1 ns; report "c " & integer'image(c) & " e " & integer'image(e) & " held " & integer'image(held) & " sum " & integer'image(sum);
    wait;
  end process;
end;

entity readsonly is end;
architecture t of readsonly is
  signal b : integer := 4;
begin
  show : process (all) begin report "b " & integer'image(b); end process;
end;

entity registers is end;
architecture t of registers is
  signal clk : bit := '0';
  signal n, m : integer := 0;
begin
  gen : process (all) begin if now < 60 ns then clk <= not clk after 5 ns; end if; end process; -- NVC runs while a clock does
  count : process (clk) begin if clk'event and clk = '1' then n <= n + 1; m <= n; end if; end process;
  look : process begin wait for 52 ns; report "n " & integer'image(n) & " m " & integer'image(m); wait; end process;
end;

entity shares is end;
architecture t of shares is
  type counter is protected
    impure function next_one return integer;
  end protected;
  type counter is protected body
    variable n : integer := 10;
    impure function next_one return integer is begin n := n + 1; return n; end;
  end protected body;
  shared variable c : counter;
  signal b : integer := 0;
begin
  count : process (all) begin report "b " & integer'image(b) & " next " & integer'image(c.next_one); end process;
  drive : process begin wait for 1 ns; b <= 1; wait for 1 ns; report "last " & integer'image(c.next_one); wait; end process;
end;

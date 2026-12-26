-- OPEN: a plain write to a signal that has a delayed write pending.
-- VHDL: `x <= 7;` is `x <= 7 after 0 fs;`: it deletes every pending
-- transaction of that driver, so the write for 5 ns never shows; and a later
-- delayed write of another value deletes a pending plain one (inertial).
-- NVC: PlainLater    "0 at 1000000 x 7", "1 at 7000000 x 7", "2 at 13000000 x 7"
--      PlainSameStep "0 at 0 x 7", "1 at 6000000 x 7", "2 at 12000000 x 7"
--      PlainThenDelayed "0 at 6000000 x 1", "1 at 12000000 x 1", "2 at 18000000 x 1"
-- Siox: the plain write and the delayed one both show.
--      PlainLater    "0 at 1000000 x 7", "1 at 5000000 x 1", "2 at 11000000 x 1"
--      PlainSameStep "0 at 0 x 7", "1 at 5000000 x 1", "2 at 11000000 x 1"
--      PlainThenDelayed "0 at 1000000 x 7", "1 at 6000000 x 1", "2 at 12000000 x 1"
-- With the delay written out (`x = 7 after 0fs;`, ZeroDelayLater) Siox does
-- as VHDL does.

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

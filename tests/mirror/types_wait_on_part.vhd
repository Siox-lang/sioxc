-- A process waits on one element of an array signal, or on one field of a record signal.
entity waitelement is end;
architecture t of waitelement is
  type int3 is array (0 to 2) of integer;
  signal a : int3 := (1, 2, 3);
begin
  w : process begin wait on a(1); report "element 1 changed at " & integer'image(now / 1 fs) & " to " & integer'image(a(1)); wait; end process;
  process begin
    wait for 1 ns; a(0) <= 5;
    wait for 1 ns; a(2) <= 9;
    wait for 1 ns; a(1) <= 7;
    wait for 1 ns; report "done " & integer'image(a(0)) & " " & integer'image(a(1)) & " " & integer'image(a(2));
    wait;
  end process;
end;

entity waitfield is end;
architecture t of waitfield is
  type pt is record x : integer; y : integer; end record;
  signal p : pt := (x => 1, y => 2);
begin
  w : process begin wait on p.y; report "field y changed at " & integer'image(now / 1 fs) & " to " & integer'image(p.y); wait; end process;
  process begin
    wait for 1 ns; p.x <= 5;
    wait for 1 ns; p.y <= 7;
    wait for 1 ns; report "done " & integer'image(p.x) & " " & integer'image(p.y);
    wait;
  end process;
end;

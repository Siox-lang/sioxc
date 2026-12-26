-- The twin of open/types_array_order.siox: see there what differs.
entity arrayorder is end;
architecture t of arrayorder is
  type int3 is array (0 to 2) of integer;
begin
  process
    variable a : int3 := (1, 2, 3); variable b : int3 := (1, 3, 0);
  begin
    report "below " & boolean'image(a < b) & " above " & boolean'image(a > b);
    b(1) := 2; report "below " & boolean'image(a < b) & " above " & boolean'image(a > b);
    wait;
  end process;
end;

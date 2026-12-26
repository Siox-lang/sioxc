-- The twin of open/types_record_equal.siox: see there what differs.
entity recordequal is end;
architecture t of recordequal is
  type pt is record x : integer; y : integer; end record;
begin
  process
    variable p : pt := (x => 1, y => 2);
    variable q : pt := (x => 1, y => 3);
  begin
    report "equal " & boolean'image(p = q) & " unequal " & boolean'image(p /= q);
    q.y := 2; report "equal " & boolean'image(p = q) & " unequal " & boolean'image(p /= q);
    wait;
  end process;
end;

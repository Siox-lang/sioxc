-- Two slices of an array compared with `=`, and a slice with an aggregate.
entity slicecompare is end;
architecture t of slicecompare is
  type ints is array (natural range <>) of integer;
begin
  process
    variable a : ints(0 to 5) := (40, 50, 20, 30, 40, 50);
  begin
    report "slice with slice " & boolean'image(a(0 to 1) = a(4 to 5)) & " " & boolean'image(a(1 to 2) = a(4 to 5));
    report "slice with aggregate " & boolean'image(a(2 to 3) = (20, 30));
    wait;
  end process;
end;

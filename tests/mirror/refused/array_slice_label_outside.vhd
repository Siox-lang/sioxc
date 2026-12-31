-- A constant index that is no label of the slice.
entity outside is end;
architecture t of outside is
  type ints is array (integer range <>) of integer;
begin
  process
    variable v : ints(0 to 4) := (10, 11, 12, 13, 14);
  begin
    report "none " & integer'image(v(1 to 3)(0));
    wait;
  end process;
end;

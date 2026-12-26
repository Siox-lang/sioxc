-- The twin of open/types_enum_val.siox: see there what differs.
entity enumval is end;
architecture t of enumval is
  type state is (idle, start, shift, done);
begin
  process
    variable n : integer := 3;
    variable s : state := idle;
  begin
    s := state'val(n); report "val " & state'image(s);
    n := n - 3; s := state'val(n); report "val " & state'image(s);
    wait;
  end process;
end;

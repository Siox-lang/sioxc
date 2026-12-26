-- The twin of open/types_slice_runtime.siox: see there what differs.
entity sliceruntime is end;
architecture t of sliceruntime is
  type ints is array (natural range <>) of integer;
begin
  process
    variable a : ints(0 to 5) := (0, 10, 20, 30, 40, 50);
    variable k : integer := 3;
    variable s : ints(0 to 1) := (0, 0);
  begin
    s := a(k to k + 1);
    report "slice " & integer'image(s(0)) & " " & integer'image(s(1));
    k := 5; report "from 5";
    s := a(k to k + 1);
    report "not reached " & integer'image(s(0));
    wait;
  end process;
end;

-- The twin of open/types_loop_null_range.siox: see there what differs.
entity loopnullrange is end;
architecture t of loopnullrange is
  type ints is array (natural range <>) of integer;
begin
  process
    variable ns : ints(0 to 3) := (2, 0, -1, -2);
    variable n : integer := 0; variable c : integer := 0; variable last : integer := 99;
  begin
    for k in ns'range loop
      n := ns(k);
      c := 0; last := 99;
      for i in 0 to n loop c := c + 1; last := i; end loop;
      report "n " & integer'image(n) & ": " & integer'image(c) & " passes, last " & integer'image(last);
    end loop;
    wait;
  end process;
end;

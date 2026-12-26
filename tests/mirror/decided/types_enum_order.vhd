-- The twin of open/types_enum_order.siox: see there what differs.
entity enumorder is end;
architecture t of enumorder is
  type state is (idle, start, shift, done);
begin
  process
    variable a : state := start; variable b : state := shift;
  begin
    report "lt " & boolean'image(a < b) & " le " & boolean'image(a <= b) & " gt " & boolean'image(a > b) & " ge " & boolean'image(a >= b);
    report "first below last " & boolean'image(idle < done);
    wait;
  end process;
end;

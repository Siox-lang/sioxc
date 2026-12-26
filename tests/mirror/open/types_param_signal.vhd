-- The twin of open/types_param_signal.siox: see there what differs.
entity copysignal is end;
architecture t of copysignal is
  procedure show_later (v : in integer) is begin
    wait for 2 ns; report "the parameter is " & integer'image(v);
  end;
  signal v : integer := 1;
begin
  other : process begin wait for 1 ns; v <= 2; wait; end process;
  process begin
    show_later(v); report "v is " & integer'image(v);
    wait;
  end process;
end;

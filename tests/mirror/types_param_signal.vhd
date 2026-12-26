-- A parameter of class constant holds the value of the actual at the call, also after a wait.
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

-- The twin of open/types_fn_overload.siox: see there what differs.
entity fnoverload is end;
architecture t of fnoverload is
  function show (a : integer) return integer is begin return a + 1; end;
  function show (a : bit) return integer is begin if a = '1' then return 100; end if; return 200; end;
begin
  process
    variable b : bit := '1';
  begin
    report "show " & integer'image(show(3)) & " " & integer'image(show(b));
    wait;
  end process;
end;

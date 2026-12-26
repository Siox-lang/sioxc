-- The twin of open/types_loop_exit.siox: see there what differs.
entity loopexit is end;
architecture t of loopexit is
begin
  process
    variable n : integer := 0;
  begin
    for i in 0 to 9 loop next when i = 2; exit when i = 5; n := n + i; end loop;
    report "n " & integer'image(n);
    wait;
  end process;
end;

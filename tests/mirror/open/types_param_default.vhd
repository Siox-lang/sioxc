-- The twin of open/types_param_default.siox: see there what differs.
entity paramdefault is end;
architecture t of paramdefault is
  function scale (a : integer; k : integer := 2) return integer is begin return a * k; end;
begin
  process begin report "scale " & integer'image(scale(3)) & " " & integer'image(scale(3, 5)); wait; end process;
end;

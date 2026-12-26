-- open (numeric): a whole array given to an array of a narrower element subtype. NVC is the lenient one.
-- Siox reports: `xs 1 2 3`, `before`, failed (the element 10 is outside 0..9).
-- NVC reports: `xs 1 2 3`, `before`, `xs 1 2 10`, ok.
-- In VHDL the two arrays are two types, so the twin writes the type conversion `digits(wide)`;
-- my reading is that VHDL-2008 converts and checks each element; NVC 1.23.1 does not check.
entity whole is end;
architecture t of whole is
  type ints is array (0 to 2) of integer;
  type digits is array (0 to 2) of integer range 0 to 9;
begin
  process
    variable wide : ints := (1, 2, 3); variable xs : digits := (0, 0, 0);
  begin
    xs := digits(wide); report "xs " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    wide(2) := 10;
    report "before";
    xs := digits(wide); report "xs " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    wait;
  end process;
end;

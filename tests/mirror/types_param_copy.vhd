-- A parameter of mode in is the value at the call, also when the actual is written through another.
-- (A VHDL function has no parameter it may write: clear_then is a procedure.)
entity copyvariable is end;
architecture t of copyvariable is
  procedure twice_more (variable n : inout integer; v : in integer) is begin n := n + v; n := n + v; end;
  procedure clear_then (variable n : inout integer; v : in integer; r : out integer) is begin n := 0; r := v; end;
begin
  process
    variable a : integer := 10; variable r : integer := 0;
  begin
    twice_more(a, a); report "given twice " & integer'image(a);
    a := 10; twice_more(a, a + 0); report "given as an expression " & integer'image(a);
    a := 7; clear_then(a, a, r); report "cleared " & integer'image(a) & " returned " & integer'image(r);
    wait;
  end process;
end;

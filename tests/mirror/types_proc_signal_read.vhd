-- A procedure with a signal parameter reads the signal's current value, not what it assigned.
-- (A VHDL function has no parameter it may write: seen is a procedure.)
entity readback is end;
architecture t of readback is
  procedure read_back (signal n : inout integer; v : in integer) is begin n <= n + v; n <= n + v; end;
  procedure seen (signal n : inout integer; r : out integer) is begin n <= n + 1; r := n; end;
  signal a : integer := 7;
begin
  reader : process begin wait on a; wait for 1 ns; report "reader " & integer'image(a); wait; end process;
  process
    variable r : integer := 0;
  begin
    read_back(a, 10); report "still " & integer'image(a);
    wait for 0 fs; report "a delta later " & integer'image(a);
    seen(a, r); report "returned " & integer'image(r) & " a still " & integer'image(a);
    wait for 0 fs; report "a delta later " & integer'image(a);
    wait;
  end process;
end;

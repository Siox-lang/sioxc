-- OPEN: the event of a signal `m` in a Siox module that is named `m` too:
-- Siox does not build it (E-P001). See the .siox file.
entity changes is port (m : in integer; n : out integer := 0); end;
architecture a of changes is
  signal c : integer := 0;
begin
  process (m) begin if m'event then c <= c + 1; end if; end process;
  n <= c;
end;

entity nameofmodule is end;
architecture t of nameofmodule is
  signal m : integer := 0; signal n : integer := 0;
begin
  u : entity work.changes port map (m => m, n => n);
  process begin
    wait for 1 ns; m <= 1; wait for 1 ns; report "one change " & integer'image(n) & " was " & integer'image(m'last_value);
    m <= 1; wait for 1 ns; report "the same value " & integer'image(n) & " was " & integer'image(m'last_value);
    m <= 4; wait for 1 ns; m <= 5; wait for 1 ns; report "two more " & integer'image(n) & " was " & integer'image(m'last_value);
    wait;
  end process;
end;

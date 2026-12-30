-- The twin of logic_vector_initial.siox: what an unsigned or signed that nothing initialises starts with.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity uninitialisedvector is end;
architecture t of uninitialisedvector is
  signal u : unsigned(3 downto 0);
  signal g : signed(2 downto 0);
  function i (s : std_logic) return string is begin return std_logic'image(s); end;
begin
  reader : process
    variable v : unsigned(1 downto 0);
    variable n : unsigned(3 downto 0);
  begin
    report "unsigned " & i(u(3)) & " " & i(u(2)) & " " & i(u(1)) & " " & i(u(0));
    report "signed " & i(g(2)) & " " & i(g(1)) & " " & i(g(0));
    report "variable " & i(v(1)) & " " & i(v(0));
    wait for 1 ns; wait for 0 fs;
    report "after an element was written " & i(u(3)) & " " & i(u(2)) & " " & i(u(1)) & " " & i(u(0));
    n := u + 1;
    report "next " & i(n(3)) & " " & i(n(2)) & " " & i(n(1)) & " " & i(n(0));
    wait;
  end process;
  writer : process begin wait for 1 ns; u(1) <= '1'; wait; end process;
end;

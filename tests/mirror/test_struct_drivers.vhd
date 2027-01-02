-- A process drives the fields of a record and the elements of an array that
-- it assigns, and no other.

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
package busses is
  type bus_t is record a : std_logic; v : unsigned(3 downto 0); n : integer; end record;
  type words_t is record a, b : std_logic_vector(0 to 3); end record;
  type two_t is record a, b : std_logic; end record;
  type bus_array is array (natural range <>) of bus_t;
  type words_array is array (natural range <>) of words_t;
  type ints is array (natural range <>) of integer;
end;

library ieee; use ieee.std_logic_1164.all;
entity outp is port (i : in std_logic; o : out std_logic); end;
architecture a of outp is begin o <= i; end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.busses.all;
entity fields is end;
architecture t of fields is
  signal s : bus_t;
begin
  process begin s.a <= '0'; s.n <= 1; wait; end process;
  process begin s.a <= '1'; s.v <= "0101"; wait for 1 ns; report "a " & std_logic'image(s.a) & " v " & std_logic'image(s.v(0)) & " n " & integer'image(s.n); s.a <= 'Z'; wait for 1 ns; report "a " & std_logic'image(s.a); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.busses.all;
entity infield is end;
architecture t of infield is
  signal s : bus_t;
begin
  process begin s.v(1) <= '0'; wait; end process;
  process begin s.v(1) <= '1'; s.v(0) <= '1'; wait for 1 ns; report "v " & std_logic'image(s.v(3)) & std_logic'image(s.v(2)) & std_logic'image(s.v(1)) & std_logic'image(s.v(0)); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.busses.all;
entity fieldonport is end;
architecture t of fieldonport is
  signal s : bus_t; signal i : std_logic := '1'; signal seen : std_logic;
begin
  p : entity work.outp port map (i => i, o => s.a);
  q : entity work.outp port map (i => s.a, o => seen);
  process begin
    wait for 1 ns; report "a " & std_logic'image(s.a) & " seen " & std_logic'image(seen);
    s.a <= '0'; wait for 1 ns; report "a " & std_logic'image(s.a) & " seen " & std_logic'image(seen);
    s.a <= 'Z'; wait for 1 ns; report "a " & std_logic'image(s.a) & " seen " & std_logic'image(seen);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.busses.all;
entity elementonport is end;
architecture t of elementonport is
  signal s : bus_t; signal i : std_logic := '1';
begin
  p : entity work.outp port map (i => i, o => s.v(2));
  process begin
    wait for 1 ns; report "v " & std_logic'image(s.v(2)) & std_logic'image(s.v(1));
    s.v(2) <= '0'; wait for 1 ns; report "v " & std_logic'image(s.v(2)) & std_logic'image(s.v(1));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.busses.all;
entity structstarted is end;
architecture t of structstarted is
  signal s : bus_t := ('1', "0000", 7);
begin
  process begin wait for 1 ns; s.a <= '0'; wait; end process;
  process begin report "a " & std_logic'image(s.a) & " n " & integer'image(s.n); wait for 2 ns; report "a " & std_logic'image(s.a) & " n " & integer'image(s.n); s.a <= '0'; s.n <= 8; wait for 1 ns; report "a " & std_logic'image(s.a) & " n " & integer'image(s.n); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.busses.all;
entity elements is end;
architecture t of elements is
  signal w : bus_array(0 to 1);
begin
  process begin w(0).a <= '0'; w(1).a <= '1'; wait; end process;
  process begin w(1).a <= '0'; w(0).n <= 4; wait for 1 ns; report std_logic'image(w(0).a) & " " & std_logic'image(w(1).a) & " " & integer'image(w(0).n); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.busses.all;
entity wholestruct is end;
architecture t of wholestruct is
  signal w : words_array(0 to 1); signal c : words_t;
begin
  process begin w(0) <= ("0000", "1111"); wait; end process;
  process begin w(0).b <= "1100"; wait for 1 ns; report to_string(w(0).a) & " " & to_string(w(0).b); c <= w(0); wait for 1 ns; report to_string(c.a) & " " & to_string(c.b); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.busses.all;
entity structindex is end;
architecture t of structindex is
  signal w : words_array(0 to 1); signal k : integer := 1;
begin
  process begin w(0).a <= "1111"; wait; end process;
  process begin w(k).a <= "0000"; wait for 1 ns; report to_string(w(0).a) & " " & to_string(w(1).a); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.busses.all;
entity arrayapart is end;
architecture t of arrayapart is
  signal s : ints(0 to 2) := (0, 0, 0);
begin
  process begin s(0) <= 1; wait; end process;
  process begin s(1) <= 2; wait for 1 ns; report integer'image(s(0)) & " " & integer'image(s(1)) & " " & integer'image(s(2)); wait; end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.busses.all;
entity hold is port (p : inout two_t; en : in std_logic); end;
architecture a of hold is begin p.a <= '1' when en = '1' else 'Z'; p.b <= 'Z'; end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.busses.all;
entity inoutstruct is end;
architecture t of inoutstruct is
  signal t : two_t; signal en : std_logic := '1';
begin
  d : entity work.hold port map (p => t, en => en);
  process begin
    t.a <= '0'; wait for 1 ns; report std_logic'image(t.a) & std_logic'image(t.b);
    t.a <= 'Z'; t.b <= '0'; wait for 1 ns; report std_logic'image(t.a) & std_logic'image(t.b);
    en <= '0'; wait for 1 ns; report std_logic'image(t.a) & std_logic'image(t.b);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.busses.all;
entity undriven is end;
architecture t of undriven is
  signal u : unsigned(3 downto 0);
begin
  process begin u(1) <= '1'; wait; end process;
  process begin u(1) <= '0'; wait for 1 ns; report std_logic'image(u(3)) & std_logic'image(u(2)) & std_logic'image(u(1)) & std_logic'image(u(0)); wait; end process;
end;

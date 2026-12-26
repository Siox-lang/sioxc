-- The twins of types_array.siox.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
package types_array_p is
  type int3 is array (0 to 2) of integer;
  type int4 is array (0 to 3) of integer;
  type byte3 is array (0 to 2) of unsigned(7 downto 0);
  function total (xs : int3) return integer;
  function img (a : int3) return string;
  function img (a : int4) return string;
  function img (m : byte3) return string;
end package;
package body types_array_p is
  function total (xs : int3) return integer is
    variable s : integer := 0;
  begin
    for i in xs'range loop s := s + xs(i); end loop;
    return s;
  end;
  function img (a : int3) return string is begin
    return integer'image(a(0)) & " " & integer'image(a(1)) & " " & integer'image(a(2));
  end;
  function img (a : int4) return string is begin
    return integer'image(a(0)) & " " & integer'image(a(1)) & " " & integer'image(a(2)) & " " & integer'image(a(3));
  end;
  function img (m : byte3) return string is begin
    return integer'image(to_integer(m(0))) & " " & integer'image(to_integer(m(1))) & " " & integer'image(to_integer(m(2)));
  end;
end package body;

use work.types_array_p.all;
entity rev is port (a : in int3; y : out int3 := (0, 0, 0)); end;
architecture a of rev is begin
  g : for i in 0 to 2 generate y(i) <= a(2 - i); end generate;
end;

use work.types_array_p.all;
entity shift is port (clk : in bit; d : in integer; q : out int3 := (0, 0, 0)); end;
architecture a of shift is
  signal r : int3 := (0, 0, 0);
begin
  process (clk) begin
    if clk'event and clk = '1' then
      for i in 1 to 2 loop r(i) <= r(i - 1); end loop;
      r(0) <= d;
    end if;
  end process;
  q <= r;
end;

use work.types_array_p.all;
entity events is port (a : in int3; whole : out integer := 0; first : out integer := 0; last : out integer := 0); end;
architecture a of events is
  signal w : integer := 0; signal f : integer := 0; signal l : integer := 0;
begin
  process (a) begin if a'event then w <= w + 1; end if; end process;
  process (a(0)) begin if a(0)'event then f <= f + 1; end if; end process;
  process (a(2)) begin if a(2)'event then l <= l + 1; end if; end process;
  whole <= w; first <= f; last <= l;
end;

use work.types_array_p.all;
entity elementwrite is end;
architecture t of elementwrite is
  signal a : int4 := (10, 20, 30, 40);
begin
  reader : process begin wait on a; wait for 1 ns; report "reader " & img(a); wait; end process;
  process begin
    a(1) <= 21; report "written: " & img(a);
    wait for 0 fs; report "a delta later: " & img(a);
    a(0) <= 11; a(3) <= 41; report "two written: " & img(a);
    wait for 0 fs; report "two in one delta: " & img(a);
    a(2) <= 1; a(2) <= 2; wait for 0 fs; report "one twice: " & img(a);
    a(0) <= a(3); a(3) <= a(0); wait for 0 fs; report "exchanged: " & img(a);
    a(1) <= a(1) + 1; a(1) <= a(1) + 1; wait for 0 fs; report "counted once: " & img(a);
    wait;
  end process;
end;

use work.types_array_p.all;
entity arraywhole is end;
architecture t of arraywhole is
  signal a : int3 := (1, 2, 3);
  signal b : int3 := (0, 0, 0);
begin
  reader : process begin wait on b; wait for 1 ns; report "reader " & img(a) & " " & img(b); wait; end process;
  process begin
    b <= a; report "copied, still " & img(b);
    wait for 0 fs; report "a delta later " & img(b);
    b <= (7, 8, 9); b(1) <= 0;
    wait for 0 fs; report "aggregate then element " & img(b);
    b(2) <= 5; b <= (4, 4, 4);
    wait for 0 fs; report "element then aggregate " & img(b);
    b <= (a(2), a(1), a(0)); a <= b;
    wait for 0 fs; report "a " & img(a) & " b " & img(b);
    wait;
  end process;
end;

use work.types_array_p.all;
entity arrayvariable is end;
architecture t of arrayvariable is
begin
  process
    variable a : int3 := (1, 2, 3);
    variable b : int3 := (0, 0, 0);
  begin
    b := a; report "copied at once " & img(b);
    report "equal " & boolean'image(a = b) & " unequal " & boolean'image(a /= b);
    b(1) := 9; report "the copy " & img(b) & " the first " & img(a);
    report "equal " & boolean'image(a = b) & " unequal " & boolean'image(a /= b);
    a(0) := a(1); a(1) := a(0); report "in order " & img(a);
    a := (b(2), b(1), b(0)); report "aggregate " & img(a);
    report "against an aggregate " & boolean'image(a = (3, 9, 1));
    wait;
  end process;
end;

use work.types_array_p.all;
entity arrayport is end;
architecture t of arrayport is
  signal a : int3 := (1, 2, 3);
  signal y : int3 := (0, 0, 0);
begin
  u : entity work.rev port map (a => a, y => y);
  process begin
    report "at start y " & img(y);
    wait for 0 fs; report "a delta later y " & img(y);
    a(0) <= 7;
    wait for 0 fs; report "a " & img(a) & " y " & img(y);
    wait for 0 fs; report "a " & img(a) & " y " & img(y);
    a <= (4, 5, 6);
    wait for 1 ns; report "a " & img(a) & " y " & img(y);
    wait;
  end process;
end;

use work.types_array_p.all;
entity arrayloop is end;
architecture t of arrayloop is
  signal a : int3 := (1, 2, 3);
  signal sum : integer := 0;
begin
  sum <= total(a);
  process
    variable n : integer := 0;
  begin
    report "at start " & integer'image(sum);
    wait for 0 fs; report "a delta later " & integer'image(sum);
    for i in 0 to 2 loop a(i) <= a(i) * 10 + i; end loop;
    wait for 0 fs; report "a " & img(a) & " sum " & integer'image(sum);
    wait for 0 fs; report "a delta later " & integer'image(sum);
    n := 0;
    for i in a'range loop n := n * 100 + a(i); end loop;
    report "by element " & integer'image(n);
    for i in 0 to 1 loop a(i + 1) <= a(i); end loop;
    wait for 1 ns; report "a " & img(a) & " sum " & integer'image(sum);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
use work.types_array_p.all;
entity arrayofvectors is end;
architecture t of arrayofvectors is
  signal m : byte3 := (x"01", x"02", x"03");
begin
  reader : process begin wait on m; wait for 1 ns; report "reader " & img(m); wait; end process;
  process begin
    m(1) <= to_unsigned(200, 8); report "written: " & img(m);
    wait for 0 fs; report "a delta later: " & img(m);
    m(1) <= m(1) + 100; m(0)(7) <= '1';
    wait for 0 fs; report "wrapped, bit set: " & img(m);
    m(2)(3 downto 0) <= m(0)(7 downto 4); m(0)(0) <= '0';
    wait for 0 fs; report "a slice of one: " & img(m);
    report "bits " & std_logic'image(m(0)(7)) & " " & std_logic'image(m(2)(3)) & " " & std_logic'image(m(2)(0));
    wait;
  end process;
end;

use work.types_array_p.all;
entity arrayregister is end;
architecture t of arrayregister is
  signal clk : bit := '0'; signal d : integer := 5;
  signal q : int3 := (0, 0, 0);
begin
  u : entity work.shift port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 0 fs; wait for 0 fs; report "a delta after the edge " & img(q);
    wait for 0 fs; report "two after " & img(q);
    d <= 6; wait for 1 ns; clk <= '0'; wait for 1 ns; report "falling " & img(q);
    clk <= '1'; wait for 1 ns; report "second " & img(q);
    clk <= '0'; d <= 7; wait for 1 ns; clk <= '1'; wait for 1 ns; report "third " & img(q);
    clk <= '0'; d <= 8; wait for 1 ns; clk <= '1'; wait for 1 ns; report "fourth " & img(q);
    wait;
  end process;
end;

use work.types_array_p.all;
entity arrayevent is end;
architecture t of arrayevent is
  signal a : int3 := (1, 2, 3);
  signal whole : integer := 0; signal first : integer := 0; signal last : integer := 0;
  function img (whole, first, last : integer) return string is begin
    return "whole " & integer'image(whole) & " first " & integer'image(first) & " last " & integer'image(last);
  end;
begin
  u : entity work.events port map (a => a, whole => whole, first => first, last => last);
  process begin
    wait for 1 ns; report "at first: " & img(whole, first, last);
    a(1) <= 5;
    wait for 1 ns; report "middle written: " & img(whole, first, last);
    a(0) <= 1;
    wait for 1 ns; report "first the same: " & img(whole, first, last);
    a(0) <= 6; a(2) <= 7;
    wait for 1 ns; report "two in one delta: " & img(whole, first, last);
    a <= (6, 5, 8);
    wait for 1 ns; report "aggregate, last new: " & img(whole, first, last);
    a <= (6, 5, 8);
    wait for 1 ns; report "aggregate, the same: " & img(whole, first, last);
    wait;
  end process;
end;

use work.types_array_p.all;
entity load is port (clk : in bit; k : in integer; a : in int4; q : out integer := 0); end;
architecture a of load is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= a(k); end if; end process;
  q <= r;
end;

use work.types_array_p.all;
entity edgereadoutside is end;
architecture t of edgereadoutside is
  signal clk : bit := '0'; signal k : integer := 3; signal a : int4 := (1, 2, 3, 4); signal q : integer := 0;
begin
  u : entity work.load port map (clk => clk, k => k, a => a, q => q);
  process begin
    clk <= '1'; wait for 1 ns; report "loaded " & integer'image(q);
    clk <= '0'; k <= 4; wait for 1 ns; report "index 4, no edge yet: " & integer'image(q);
    clk <= '1'; wait for 0 fs; report "at the edge";
    wait for 0 fs; report "not reached";
    wait for 1 ns; report "nor this";
    wait;
  end process;
end;

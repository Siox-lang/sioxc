-- The twin of logic_vec_bitwise.siox: vectors of std_logic that hold metavalues.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
package logic_vec_bitwise_p is
  type vals_t is array (0 to 8) of std_logic;
  constant VALS : vals_t := ('U', 'X', '0', '1', 'Z', 'W', 'L', 'H', '-');
  function img (s : std_ulogic) return string;
  function img (b : boolean) return string;
  -- the elements from the left, a space between
  function els (v : std_logic_vector) return string;
  function els (v : unsigned) return string;
  function els (v : signed) return string;
end package;
package body logic_vec_bitwise_p is
  function img (s : std_ulogic) return string is begin return std_ulogic'image(s); end;
  function img (b : boolean) return string is begin return boolean'image(b); end;
  function els (v : std_logic_vector) return string is
    alias x : std_logic_vector(1 to v'length) is v;
  begin
    if v'length = 1 then return img(x(1)); end if;
    return img(x(1)) & " " & els(x(2 to v'length));
  end;
  function els (v : unsigned) return string is begin return els(std_logic_vector(v)); end;
  function els (v : signed) return string is begin return els(std_logic_vector(v)); end;
end package body;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity wide is port (a, b : in unsigned(3 downto 0); both, either, flipped : out unsigned(3 downto 0)); end;
architecture x of wide is begin
  both <= a and b;
  either <= a or b;
  flipped <= not a;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_bitwise_p.all;
entity vectorand is end;
architecture t of vectorand is
begin
  process
    variable a : unsigned(8 downto 0) := "UX01ZWLH-";
    variable b : unsigned(8 downto 0);
    variable r : unsigned(8 downto 0);
  begin
    for k in 0 to 8 loop
      b := "000000000";
      for j in 0 to 8 loop b(j) := VALS(k); end loop;
      r := a and b;
      report img(VALS(k)) & " and: " & els(r);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_bitwise_p.all;
entity vectoror is end;
architecture t of vectoror is
begin
  process
    variable a : unsigned(8 downto 0) := "UX01ZWLH-";
    variable b : unsigned(8 downto 0);
    variable r : unsigned(8 downto 0);
  begin
    for k in 0 to 8 loop
      b := "000000000";
      for j in 0 to 8 loop b(j) := VALS(k); end loop;
      r := a or b;
      report img(VALS(k)) & " or: " & els(r);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_bitwise_p.all;
entity vectorxor is end;
architecture t of vectorxor is
begin
  process
    variable a : signed(8 downto 0) := "UX01ZWLH-";
    variable b : signed(8 downto 0);
    variable r : signed(8 downto 0);
  begin
    for k in 0 to 8 loop
      b := "000000000";
      for j in 0 to 8 loop b(j) := VALS(k); end loop;
      r := a xor b;
      report img(VALS(k)) & " xor: " & els(r);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_bitwise_p.all;
entity vectornegated is end;
architecture t of vectornegated is
begin
  process
    variable a : unsigned(8 downto 0) := "UX01ZWLH-";
    variable n : unsigned(8 downto 0);
    variable b : unsigned(8 downto 0);
    variable r : unsigned(8 downto 0);
  begin
    n := not a;
    report "not: " & els(n);
    for k in 0 to 2 loop
      b := "111111111";
      if k = 1 then b := "LLLLLLLLL"; end if;
      if k = 2 then b := "ZZZZZZZZZ"; end if;
      r := a nand b;
      report img(b(0)) & " nand: " & els(r);
      r := a nor b;
      report img(b(0)) & " nor: " & els(r);
      r := a xnor b;
      report img(b(0)) & " xnor: " & els(r);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_bitwise_p.all;
entity plainarray is end;
architecture t of plainarray is
begin
  process
    variable a : std_logic_vector(0 to 3) := ('0', '1', 'X', 'Z');
    variable b : std_logic_vector(0 to 3) := ('0', '1', 'X', 'Z');
    variable c : std_logic_vector(0 to 3) := ('1', '1', 'H', '-');
    variable r : std_logic_vector(0 to 3);
  begin
    r := a and c;
    report "and " & els(r);
    r := a or c;
    report "or " & els(r);
    r := not c;
    report "not " & els(r);
    report "equal to its copy " & img(a = b) & " to another " & img(a = c) & " differs " & img(a /= c);
    b(2) := 'W';
    report "after 'X' became 'W': equal " & img(a = b) & " differs " & img(a /= b);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_bitwise_p.all;
entity slicedandjoined is end;
architecture t of slicedandjoined is
begin
  process
    variable v : unsigned(7 downto 0) := "01XZWLH-";
    variable hi : unsigned(3 downto 0);
    variable lo : unsigned(3 downto 0);
    variable j : unsigned(7 downto 0);
    variable m : unsigned(3 downto 0);
  begin
    hi := v(7 downto 4);
    lo := v(3 downto 0);
    report "high " & els(hi) & " low " & els(lo);
    j := lo & hi;
    report "swapped " & els(j);
    v(5) := 'U'; v(1 downto 0) := "ZZ";
    report "written " & els(v);
    m := v(5 downto 2);
    report "middle " & els(m);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_bitwise_p.all;
entity shiftedvector is end;
architecture t of shiftedvector is
begin
  process
    variable v : unsigned(7 downto 0) := "01XZWLH-";
    variable s : unsigned(7 downto 0);
    variable lo : unsigned(3 downto 0);
    variable w : unsigned(7 downto 0);
    variable t : unsigned(1 downto 0);
  begin
    s := shift_left(v, 2);
    report "left 2: " & els(s);
    s := shift_right(v, 3);
    report "right 3: " & els(s);
    lo := v(3 downto 0);
    w := resize(lo, 8);
    report "resized: " & els(w);
    t := resize(lo, 2);
    report "truncated: " & els(t);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_bitwise_p.all;
entity signextended is end;
architecture t of signextended is
begin
  process
    variable g : signed(3 downto 0) := "X01H";
    variable e : signed(5 downto 0);
    variable r : signed(3 downto 0);
    variable h : signed(3 downto 0) := "H0Z1";
  begin
    e := resize(g, 6);
    report "extended: " & els(e);
    r := shift_right(g, 1);
    report "right 1: " & els(r);
    r := shift_left(g, 1);
    report "left 1: " & els(r);
    e := resize(h, 6);
    report "'H' as sign: " & els(e);
    r := shift_right(h, 2);
    report "right 2: " & els(r);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_vec_bitwise_p.all;
entity widegates is end;
architecture t of widegates is
  signal a : unsigned(3 downto 0) := "0000"; signal b : unsigned(3 downto 0) := "1111";
  signal both : unsigned(3 downto 0) := "0000"; signal either : unsigned(3 downto 0) := "0000"; signal flipped : unsigned(3 downto 0) := "0000";
begin
  u : entity work.wide port map (a => a, b => b, both => both, either => either, flipped => flipped);
  process begin
    wait for 1 ns; report "clean: and " & els(both) & " or " & els(either);
    a <= "01XZ"; wait for 0 fs; report "written, a delta later: and " & els(both);
    wait for 0 fs; report "two later: and " & els(both) & " not " & els(flipped);
    b <= "U0LH"; wait for 1 ns; report "and " & els(both) & " or " & els(either);
    a <= "1100"; b <= "1010"; wait for 1 ns; report "clean again: and " & els(both) & " or " & els(either) & " not " & els(flipped);
    wait;
  end process;
end;

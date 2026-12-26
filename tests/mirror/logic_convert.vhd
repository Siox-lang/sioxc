-- The twin of logic_convert.siox: to_x01, is_x, to_bit, std_match, equality, the crossing to
-- std_ulogic, a condition or a case on a metavalue, and std_match on a vector.
library ieee; use ieee.std_logic_1164.all;
package logic_convert_p is
  type vals_t is array (0 to 8) of std_logic;
  constant VALS : vals_t := ('U', 'X', '0', '1', 'Z', 'W', 'L', 'H', '-');
  function img (s : std_ulogic) return string;
  function img (b : boolean) return string;
end package;
package body logic_convert_p is
  function img (s : std_ulogic) return string is begin return std_ulogic'image(s); end;
  function img (b : boolean) return string is begin return boolean'image(b); end;
end package body;

library ieee; use ieee.std_logic_1164.all; use work.logic_convert_p.all;
entity strengthstripped is end;
architecture t of strengthstripped is
begin
  process
    variable a : std_logic;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      report img(a) & " to_x01 " & img(to_x01(a)) & " is_x " & img(is_x(a)) & " twice " & img(to_x01(to_x01(a)));
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_convert_p.all;
entity readastwovalued is end;
architecture t of readastwovalued is
begin
  process
    variable a : std_logic;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      report img(a) & " high " & img(to_bit(a) = '1') & " binary " & img(a = '0' or a = '1') & " hi-z " & img(a = 'Z');
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_convert_p.all;
entity matchtable is end;
architecture t of matchtable is
begin
  process
    variable a : std_logic;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      report img(a) & " matches: "
        & img(std_match(a, VALS(0))) & " " & img(std_match(a, VALS(1))) & " " & img(std_match(a, VALS(2))) & " " & img(std_match(a, VALS(3))) & " "
        & img(std_match(a, VALS(4))) & " " & img(std_match(a, VALS(5))) & " " & img(std_match(a, VALS(6))) & " " & img(std_match(a, VALS(7))) & " "
        & img(std_match(a, VALS(8)));
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_convert_p.all;
entity matchunknown is end;
architecture t of matchunknown is
begin
  process
    variable a : std_logic;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      report img(a) & " unknown " & img(is_x(a ?= '1'));
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_convert_p.all;
entity equaltable is end;
architecture t of equaltable is
begin
  process
    variable a : std_logic;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      report img(a) & " equals: "
        & img(a = VALS(0)) & " " & img(a = VALS(1)) & " " & img(a = VALS(2)) & " " & img(a = VALS(3)) & " " & img(a = VALS(4)) & " "
        & img(a = VALS(5)) & " " & img(a = VALS(6)) & " " & img(a = VALS(7)) & " " & img(a = VALS(8)) & " differs from 'X' " & img(a /= 'X');
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_convert_p.all;
entity unresolved is end;
architecture t of unresolved is
begin
  process
    variable a : std_logic;
    variable u : std_ulogic;
    variable l : std_logic;
    variable b0 : bit := '0'; variable b1 : bit := '1';
    variable u0, u1 : std_ulogic;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      u := std_ulogic(a);
      l := std_logic(u);
      report img(a) & " unresolved " & img(u) & " and back " & img(l) & " same " & img(l = a);
    end loop;
    u0 := to_stdulogic(b0); u1 := to_stdulogic(b1);
    report "bits " & bit'image(b0) & " " & bit'image(b1) & " become " & img(u0) & " " & img(u1);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_convert_p.all;
entity conditiononmetavalue is end;
architecture t of conditiononmetavalue is
begin
  process
    variable x : std_logic;
    variable taken : integer;
    variable other : integer;
  begin
    for k in 0 to 8 loop
      x := VALS(k);
      taken := 0;
      if x = '1' then taken := 1; elsif x = '0' then taken := 2; else taken := 3; end if;
      other := 0;
      if x /= '1' then other := 1; end if;
      if not (x = '0' or x = '1') then other := other + 10; end if;
      report img(x) & " takes branch " & integer'image(taken) & " and " & integer'image(other);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_convert_p.all;
entity caseonvalue is end;
architecture t of caseonvalue is
begin
  process
    variable x : std_logic;
    variable c : integer;
  begin
    for k in 0 to 8 loop
      x := VALS(k);
      c := 0;
      case x is
        when '0' | '1' => c := 1;
        when 'L' | 'H' => c := 2;
        when 'Z' => c := 3;
        when 'X' => c := 4;
        when others => c := 5;
      end case;
      report img(x) & " is of class " & integer'image(c);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_convert_p.all;
entity matchpattern is end;
architecture t of matchpattern is
begin
  process
    variable v : unsigned(3 downto 0);
    variable c : integer;
  begin
    for k in 0 to 6 loop
      v := "0101";
      if k = 1 then v := "0111"; end if;
      if k = 2 then v := "0H0H"; end if;
      if k = 3 then v := "01X1"; end if;
      if k = 4 then v := "0X01"; end if;
      if k = 5 then v := "1ZZZ"; end if;
      if k = 6 then v := "L1W1"; end if;
      c := 0;
      if std_match(v, "01-1") then c := 1;
      elsif std_match(v, "1---") then c := 2;
      else c := 3;
      end if;
      report img(v(3)) & " " & img(v(2)) & " " & img(v(1)) & " " & img(v(0)) & " is of class " & integer'image(c);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_convert_p.all;
entity tobit is end;
architecture t of tobit is
begin
  process
    variable a : std_logic;
    variable u : std_ulogic;
    variable b, c : bit;
  begin
    for k in 0 to 8 loop
      a := VALS(k);
      u := a;
      b := to_bit(a);
      c := to_bit(u);
      report img(a) & " to bit " & bit'image(b) & " unresolved " & bit'image(c);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity frombit is end;
architecture t of frombit is
begin
  process
    variable b0 : bit := '0'; variable b1 : bit := '1';
    variable l0, l1 : std_logic;
  begin
    l0 := to_stdulogic(b0);
    l1 := to_stdulogic(b1);
    report bit'image(b0) & " becomes " & std_logic'image(l0);
    report bit'image(b1) & " becomes " & std_logic'image(l1);
    wait;
  end process;
end;

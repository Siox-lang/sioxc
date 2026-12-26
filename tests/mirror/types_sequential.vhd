-- The twins of types_sequential.siox.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity counts is port (clk : in bit; kept : out integer := 0; fresh : out integer := 0); end;
architecture a of counts is
begin
  process (clk)
    variable n : integer := 0;
    variable m : integer;
  begin
    m := 0;
    if clk'event and clk = '1' then n := n + 1; m := m + 1; kept <= n; fresh <= m; end if;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity scan is port (v : in unsigned(3 downto 0); ones : out integer := 0; top : out integer := 0); end;
architecture a of scan is
begin
  process (v)
    variable n : integer;
  begin
    n := 0;
    top <= -1;
    for i in 0 to 3 loop if v(i) = '1' then n := n + 1; top <= i; end if; end loop;
    ones <= n;
  end process;
end;

package types_sequential_p is
  function grade (x : integer) return integer;
end package;
package body types_sequential_p is
  function grade (x : integer) return integer is begin
    if x < 0 then return -1;
    elsif x = 0 then return 0;
    elsif x < 10 and x /= 5 then return 1;
    elsif x = 5 or x = 10 then return 2;
    else return 3;
    end if;
  end;
end package body;

use work.types_sequential_p.all;
entity ifchain is end;
architecture t of ifchain is
begin
  process
    variable a : integer := 3; variable b : integer := 0;
  begin
    report "grades " & integer'image(grade(-4)) & " " & integer'image(grade(0)) & " " & integer'image(grade(4)) & " " & integer'image(grade(5));
    report "grades " & integer'image(grade(9)) & " " & integer'image(grade(10)) & " " & integer'image(grade(11));
    if a > 2 then b := 1; if a > 5 then b := 2; else b := b + 10; end if; else b := 99; end if;
    report "nested " & integer'image(b);
    if b > 100 then b := 0; elsif b > 10 then b := b + 1; if b = 12 then b := -b; end if; end if;
    report "else if " & integer'image(b);
    if not (a = 3) or b > 0 then a := 0; end if;
    report "untaken " & integer'image(a);
    wait;
  end process;
end;

entity ifsignal is end;
architecture t of ifsignal is
  signal s : integer := 0; signal t : integer := 0;
begin
  reader : process begin wait on s; wait for 1 ns; report "reader " & integer'image(s) & " " & integer'image(t); wait; end process;
  process begin
    if s = 0 then s <= 1; end if;
    if s = 1 then t <= 1; else t <= 2; end if;
    report "at once " & integer'image(s) & " " & integer'image(t);
    wait for 0 fs; report "a delta later " & integer'image(s) & " " & integer'image(t);
    if s = 1 then s <= 5; t <= s; elsif t = 2 then t <= 3; end if;
    wait for 0 fs; report "again " & integer'image(s) & " " & integer'image(t);
    wait;
  end process;
end;

entity caseranges is end;
architecture t of caseranges is
  type ints is array (natural range <>) of integer;
begin
  process
    variable xs : ints(0 to 7) := (-3, 0, 9, 10, 15, 20, 21, 100);
    variable x : integer := 0; variable r : integer := 0; variable e : integer := 0;
  begin
    for k in xs'range loop
      x := xs(k);
      r := 0;
      case x is
        when 0 to 9 => r := 1;
        when 10 | 20 => r := 2;
        when 11 to 19 => r := 3;
        when 21 => r := 4; r := r + 1;
        when others => r := -1;
      end case;
      case x is
        when integer'low to -1 => e := 0 - x;
        when 0 to 20 => e := x * 2;
        when others => e := 0;
      end case;
      report "x " & integer'image(x) & " choice " & integer'image(r) & " value " & integer'image(e);
    end loop;
    wait;
  end process;
end;

entity loopranges is end;
architecture t of loopranges is
begin
  process
    variable n : integer := 0; variable i : integer := 77; variable c : integer := 0;
  begin
    for i in 0 to 3 loop n := n * 10 + i; end loop;
    report "up " & integer'image(n);
    n := 0; for i in 3 downto 1 loop n := n * 10 + i; end loop;
    report "down " & integer'image(n);
    n := 0; for i in 5 to 5 loop n := n + i; c := c + 1; end loop;
    report "one value: " & integer'image(n) & " in " & integer'image(c) & " pass";
    n := 3; c := 0;
    for i in 1 to n loop n := n + i; c := c + 1; end loop;
    report "bounds once: " & integer'image(c) & " passes, n " & integer'image(n);
    report "i outside " & integer'image(i);
    n := 0; for a in 1 to 3 loop for b in a to 3 loop n := n * 10 + b - a; end loop; end loop;
    report "nested " & integer'image(n);
    n := 0; for a in 2 downto 0 loop for b in 0 to a loop n := n + a * b; end loop; end loop;
    report "inner bound from outer " & integer'image(n);
    wait;
  end process;
end;

entity loopsignal is end;
architecture t of loopsignal is
  type int4 is array (0 to 3) of integer;
  signal s : integer := 1; signal a : int4 := (1, 2, 3, 4);
begin
  reader : process begin
    wait on s; wait for 1 ns;
    report "reader " & integer'image(s) & " " & integer'image(a(0)) & " " & integer'image(a(1)) & " " & integer'image(a(2)) & " " & integer'image(a(3));
    wait;
  end process;
  process
    variable v : integer := 1;
  begin
    for i in 1 to 4 loop s <= s + i; v := v + i; end loop;
    report "in the loop: signal " & integer'image(s) & " variable " & integer'image(v);
    wait for 0 fs; report "a delta later: signal " & integer'image(s);
    for i in 1 to 3 loop a(i) <= a(i - 1); end loop;
    wait for 0 fs; report "shifted " & integer'image(a(0)) & " " & integer'image(a(1)) & " " & integer'image(a(2)) & " " & integer'image(a(3));
    for i in 0 to 3 loop a(0) <= a(0) + a(i); end loop;
    wait for 0 fs; report "summed into a signal " & integer'image(a(0));
    wait;
  end process;
end;

entity whilewaits is end;
architecture t of whilewaits is
  signal clk : bit := '0'; signal ticks : integer := 0;
begin
  clock : process begin for i in 1 to 8 loop wait for 1 ns; clk <= not clk; end loop; wait; end process;
  reader : process begin wait for 4 ns; report "reader at 4 ns: ticks " & integer'image(ticks); wait; end process;
  process
    variable n : integer := 5; variable seen : integer := 0;
    variable t : integer := 0;
  begin
    while n < 5 loop n := n + 1; seen := seen + 1; end loop;
    report "no pass: " & integer'image(n) & " " & integer'image(seen);
    while n < 8 loop
      wait until clk'event and clk = '1';
      t := 0;
      t := t + n; n := n + 1; seen := seen + t;
      ticks <= ticks + 1;
      report "pass n " & integer'image(n) & " t " & integer'image(t) & " seen " & integer'image(seen) & " ticks " & integer'image(ticks);
    end loop;
    wait for 0 fs; report "after: n " & integer'image(n) & " seen " & integer'image(seen) & " ticks " & integer'image(ticks);
    while ticks /= 4 loop ticks <= ticks + 1; wait for 0 fs; end loop;
    report "signal in the condition: " & integer'image(ticks);
    wait;
  end process;
end;

entity loopleave is end;
architecture t of loopleave is
  type ints is array (natural range <>) of integer;
begin
  process
    variable xs : ints(0 to 5) := (4, 7, 0, 9, 7, 2);
    variable n : integer := 0; variable found : integer := -1;
    variable k : integer := 0;
  begin
    for i in 0 to 5 loop exit when xs(i) = 0; n := n + xs(i); end loop;
    report "sum to the first zero " & integer'image(n);
    for i in 0 to 5 loop if xs(i) = 7 then found := i; exit; end if; end loop;
    report "first 7 at " & integer'image(found);
    n := 0; for i in 0 to 5 loop next when xs(i) rem 2 /= 0; n := n * 10 + xs(i); end loop;
    report "odd ones skipped " & integer'image(n);
    n := 0;
    outer : for a in 0 to 2 loop for b in 0 to 2 loop exit outer when a * b = 2; n := n + 1; end loop; end loop;
    report "both loops left after " & integer'image(n) & " passes";
    n := 0; k := 0;
    while k < 6 loop exit when xs(k) = 9; n := n + 1; k := k + 1; end loop;
    report "while stopped at " & integer'image(k) & " after " & integer'image(n);
    wait;
  end process;
end;

entity processvariable is end;
architecture t of processvariable is
  signal clk : bit := '0'; signal kept : integer := 0; signal fresh : integer := 0;
begin
  u : entity work.counts port map (clk => clk, kept => kept, fresh => fresh);
  process begin
    for i in 1 to 3 loop
      clk <= '1'; wait for 1 ns; report "edge " & integer'image(i) & " kept " & integer'image(kept) & " fresh " & integer'image(fresh);
      clk <= '0'; wait for 1 ns; report "falling " & integer'image(i) & " kept " & integer'image(kept) & " fresh " & integer'image(fresh);
    end loop;
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity loophardware is end;
architecture t of loophardware is
  signal v : unsigned(3 downto 0) := "0000"; signal ones : integer := 0; signal top : integer := 0;
begin
  u : entity work.scan port map (v => v, ones => ones, top => top);
  process begin
    report "at start ones " & integer'image(ones) & " top " & integer'image(top);
    wait for 0 fs; report "a delta later ones " & integer'image(ones) & " top " & integer'image(top);
    v <= "0110"; wait for 0 fs; report "written: ones " & integer'image(ones) & " top " & integer'image(top);
    wait for 0 fs; report "a delta later ones " & integer'image(ones) & " top " & integer'image(top);
    v <= "1011"; wait for 1 ns; report "ones " & integer'image(ones) & " top " & integer'image(top);
    v(3) <= '0'; v(0) <= '0'; wait for 1 ns; report "ones " & integer'image(ones) & " top " & integer'image(top);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity casepattern is end;
architecture t of casepattern is
  type vecs is array (0 to 5) of unsigned(3 downto 0);
  function kind (v : unsigned(3 downto 0)) return integer is begin
    case? v is
      when "00--" => return 0;
      when "01-1" => return 1;
      when "1---" => return 2;
      when others => return 3;
    end case?;
  end;
begin
  process
    variable vs : vecs := ("0010", "0101", "0110", "1111", "0111", "1000");
  begin
    for i in vs'range loop report "v " & integer'image(to_integer(vs(i))) & " kind " & integer'image(kind(vs(i))); end loop;
    wait;
  end process;
end;

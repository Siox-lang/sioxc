-- The twin of logic_init.siox: what a std_logic that nothing initialises starts with.
library ieee; use ieee.std_logic_1164.all;
package logic_init_p is
  type arr_t is array (0 to 2) of std_logic;
  type pair is record a : std_logic; b : std_logic; end record;
  function img (s : std_ulogic) return string;
  function img (b : boolean) return string;
end package;
package body logic_init_p is
  function img (s : std_ulogic) return string is begin return std_ulogic'image(s); end;
  function img (b : boolean) return string is begin return boolean'image(b); end;
end package body;

library ieee; use ieee.std_logic_1164.all;
entity pass is port (a : in std_logic; y : out std_logic); end;
architecture x of pass is begin y <= a; end;

library ieee; use ieee.std_logic_1164.all;
entity inv is port (a : in std_logic; y : out std_logic); end;
architecture x of inv is begin y <= not a; end;

library ieee; use ieee.std_logic_1164.all;
entity silent is port (a : in std_logic; y : out std_logic); end;
architecture x of silent is begin end;

library ieee; use ieee.std_logic_1164.all;
entity reg is port (clk, d : in std_logic; q, nq : out std_logic); end;
architecture x of reg is
  signal r : std_logic;
begin
  process (clk) begin if rising_edge(clk) then r <= d; end if; end process;
  q <= r;
  nq <= not r;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_init_p.all;
entity uninitialisedsignal is end;
architecture t of uninitialisedsignal is
  signal s : std_logic;
begin
  reader : process begin
    report "at start " & img(s);
    wait for 0 fs; report "a delta later " & img(s);
    wait for 1 ns; report "at 1ns " & img(s) & " event " & img(s'event);
    wait for 0 fs; report "a delta later " & img(s) & " event " & img(s'event) & " old " & img(s'last_value);
    wait;
  end process;
  writer : process begin wait for 1 ns; s <= '1'; wait; end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_init_p.all;
entity uninitialisedvariable is end;
architecture t of uninitialisedvariable is
begin
  process
    variable v : std_logic;
    variable w : std_ulogic;
  begin
    report "variables " & img(v) & " " & img(w);
    report "is 'U' " & img(v = 'U') & " is 'X' " & img(v = 'X') & " not " & img(not v) & " and '0' " & img(v and '0');
    v := '0';
    report "written " & img(v);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_init_p.all;
entity uninitialisedaggregate is end;
architecture t of uninitialisedaggregate is
  signal xs : arr_t;
  signal p : pair;
begin
  reader : process begin
    report "array " & img(xs(0)) & " " & img(xs(1)) & " " & img(xs(2));
    report "record " & img(p.a) & " " & img(p.b);
    wait for 1 ns;
    report "at 1ns " & img(xs(0)) & " " & img(xs(1)) & " " & img(xs(2));
    wait for 0 fs;
    report "a delta later " & img(xs(0)) & " " & img(xs(1)) & " " & img(xs(2)) & " record " & img(p.a) & " " & img(p.b);
    wait;
  end process;
  writer : process begin wait for 1 ns; xs(2) <= 'H'; p.b <= 'L'; wait; end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_init_p.all;
entity uninitialisedport is end;
architecture t of uninitialisedport is
  signal a : std_logic; signal y : std_logic; signal n : std_logic := '0'; signal z : std_logic := '1';
begin
  u1 : entity work.pass port map (a => a, y => y);
  u2 : entity work.inv port map (a => a, y => n);
  u3 : entity work.silent port map (a => a, y => z);
  process begin
    report "at start a " & img(a) & " y " & img(y) & " n " & img(n) & " z " & img(z);
    wait for 0 fs; report "a delta later y " & img(y) & " n " & img(n) & " z " & img(z);
    a <= '0'; wait for 0 fs; report "a written: y " & img(y) & " n " & img(n) & " z " & img(z);
    wait for 0 fs; report "a delta later y " & img(y) & " n " & img(n) & " z " & img(z);
    wait for 1 ns; report "at 1ns y " & img(y) & " n " & img(n) & " z " & img(z);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_init_p.all;
entity uninitialisedregister is end;
architecture t of uninitialisedregister is
  signal clk : std_logic := '0'; signal d : std_logic := '1'; signal q : std_logic := '0'; signal nq : std_logic := '0';
begin
  u : entity work.reg port map (clk => clk, d => d, q => q, nq => nq);
  process begin
    report "at start q " & img(q) & " nq " & img(nq);
    wait for 1 ns; report "before a clock q " & img(q) & " nq " & img(nq);
    clk <= '1'; wait for 0 fs; report "edge, a delta later q " & img(q) & " nq " & img(nq);
    wait for 0 fs; report "two later q " & img(q) & " nq " & img(nq);
    wait for 0 fs; report "three later q " & img(q) & " nq " & img(nq);
    wait for 0 fs; report "four later q " & img(q) & " nq " & img(nq);
    wait;
  end process;
end;

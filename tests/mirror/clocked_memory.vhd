-- Memories: a RAM as an array written at the clock edge, read at once or
-- through a register (reading the cell that is written: the old data or the
-- new), two writes at one edge, a ROM as a constant array, a memory held
-- in a process variable, and a first-in first-out store.
package memory is
  type ints is array (0 to 3) of integer;
  constant table : ints := (3, 1, 4, 15);
end;

use work.memory.all;
entity ramnow is port (clk : in bit; we : in bit; wa : in integer; wd : in integer; ra : in integer; rd : out integer := 0); end;
architecture a of ramnow is
  signal mem : ints := (10, 11, 12, 13);
begin
  process (clk) begin if clk'event and clk = '1' then if we = '1' then mem(wa) <= wd; end if; end if; end process;
  rd <= mem(ra);
end;

use work.memory.all;
entity ramold is port (clk : in bit; we : in bit; wa : in integer; wd : in integer; ra : in integer; rd : out integer := 0); end;
architecture a of ramold is
  signal mem : ints := (10, 11, 12, 13); signal r : integer := 0;
begin
  process (clk) begin
    if clk'event and clk = '1' then
      if we = '1' then mem(wa) <= wd; end if;
      r <= mem(ra);
    end if;
  end process;
  rd <= r;
end;

use work.memory.all;
entity ramnew is port (clk : in bit; we : in bit; wa : in integer; wd : in integer; ra : in integer; rd : out integer := 0); end;
architecture a of ramnew is
  signal mem : ints := (10, 11, 12, 13); signal r : integer := 0;
begin
  process (clk) begin
    if clk'event and clk = '1' then
      if we = '1' then mem(wa) <= wd; end if;
      if we = '1' and wa = ra then r <= wd; else r <= mem(ra); end if;
    end if;
  end process;
  rd <= r;
end;

use work.memory.all;
entity ramaddress is port (clk : in bit; we : in bit; wa : in integer; wd : in integer; ra : in integer; rd : out integer := 0); end;
architecture a of ramaddress is
  signal mem : ints := (10, 11, 12, 13); signal a : integer := 0;
begin
  process (clk) begin
    if clk'event and clk = '1' then
      if we = '1' then mem(wa) <= wd; end if;
      a <= ra;
    end if;
  end process;
  rd <= mem(a);
end;

use work.memory.all;
entity ramtwice is port (clk : in bit; a1 : in integer; a2 : in integer; sum : out integer := 0); end;
architecture a of ramtwice is
  signal mem : ints := (0, 0, 0, 0);
begin
  process (clk) begin if clk'event and clk = '1' then mem(a1) <= 5; mem(a2) <= 7; end if; end process;
  sum <= mem(0) + 10 * mem(1) + 100 * mem(2) + 1000 * mem(3);
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity ramvector is port (clk : in bit; we : in bit; a : in unsigned(1 downto 0); wd : in unsigned(7 downto 0);
                          rd : out unsigned(7 downto 0) := x"00"; after_a : out unsigned(7 downto 0) := x"00"); end;
architecture a of ramvector is
  type bytes is array (0 to 3) of unsigned(7 downto 0);
  signal mem : bytes := (x"01", x"02", x"03", x"04");
begin
  process (clk) begin if clk'event and clk = '1' then if we = '1' then mem(to_integer(a)) <= wd; end if; end if; end process;
  rd <= mem(to_integer(a)); after_a <= mem(to_integer(a + 1));
end;

use work.memory.all;
entity rom is port (clk : in bit; a : in integer; now_q : out integer := 0; registered : out integer := 0); end;
architecture a of rom is
  signal r : integer := 0;
begin
  now_q <= table(a);
  process (clk) begin if clk'event and clk = '1' then r <= table(a); end if; end process;
  registered <= r;
end;

entity readsatonce is end;
architecture t of readsatonce is
  signal clk : bit := '0'; signal we : bit := '1'; signal wa : integer := 2; signal wd : integer := 50;
  signal ra : integer := 2; signal rd : integer := 0;
begin
  u : entity work.ramnow port map (clk => clk, we => we, wa => wa, wd => wd, ra => ra, rd => rd);
  process begin
    report "at start rd " & integer'image(rd);
    wait for 0 fs; report "one delta later rd " & integer'image(rd);
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "at the edge rd " & integer'image(rd);
    wait for 0 fs; report "one delta later rd " & integer'image(rd);
    wait for 0 fs; report "two deltas later rd " & integer'image(rd);
    ra <= 3;
    wait for 0 fs; report "address seen rd " & integer'image(rd);
    wait for 0 fs; report "one delta later rd " & integer'image(rd);
    wait;
  end process;
end;

entity writeenable is end;
architecture t of writeenable is
  signal clk : bit := '0'; signal we : bit := '0'; signal wa : integer := 1; signal wd : integer := 50;
  signal ra : integer := 1; signal rd : integer := 0;
begin
  u : entity work.ramnow port map (clk => clk, we => we, wa => wa, wd => wd, ra => ra, rd => rd);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "not enabled rd " & integer'image(rd);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 0 fs; we <= '1'; wait for 1 ns; report "enabled a delta late rd " & integer'image(rd);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "enabled rd " & integer'image(rd);
    ra <= 0; wait for 1 ns; report "cell 0 rd " & integer'image(rd);
    ra <= 2; wait for 1 ns; report "cell 2 rd " & integer'image(rd);
    wait;
  end process;
end;

entity readold is end;
architecture t of readold is
  signal clk : bit := '0'; signal we : bit := '1'; signal wa : integer := 2; signal wd : integer := 50;
  signal ra : integer := 2; signal rd : integer := 0;
begin
  u : entity work.ramold port map (clk => clk, we => we, wa => wa, wd => wd, ra => ra, rd => rd);
  process begin
    wait for 1 ns; report "before rd " & integer'image(rd);
    clk <= '1'; wait for 1 ns; report "written and read rd " & integer'image(rd);
    clk <= '0'; we <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "read again rd " & integer'image(rd);
    wait;
  end process;
end;

entity readnew is end;
architecture t of readnew is
  signal clk : bit := '0'; signal we : bit := '1'; signal wa : integer := 2; signal wd : integer := 50;
  signal ra : integer := 2; signal rd : integer := 0;
begin
  u : entity work.ramnew port map (clk => clk, we => we, wa => wa, wd => wd, ra => ra, rd => rd);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "written and read rd " & integer'image(rd);
    clk <= '0'; wa <= 1; wd <= 60; wait for 1 ns; clk <= '1'; wait for 1 ns; report "another cell written rd " & integer'image(rd);
    clk <= '0'; we <= '0'; ra <= 1; wait for 1 ns; clk <= '1'; wait for 1 ns; report "that cell read rd " & integer'image(rd);
    wait;
  end process;
end;

entity readbyaddress is end;
architecture t of readbyaddress is
  signal clk : bit := '0'; signal we : bit := '1'; signal wa : integer := 2; signal wd : integer := 50;
  signal ra : integer := 2; signal rd : integer := 0;
begin
  u : entity work.ramaddress port map (clk => clk, we => we, wa => wa, wd => wd, ra => ra, rd => rd);
  process begin
    wait for 1 ns; report "before rd " & integer'image(rd);
    clk <= '1';
    wait for 0 fs; wait for 0 fs; report "one delta after the edge rd " & integer'image(rd);
    wait for 0 fs; report "two deltas after the edge rd " & integer'image(rd);
    wait for 1 ns; clk <= '0'; ra <= 3; wd <= 70; wait for 1 ns; report "address changed, no edge rd " & integer'image(rd);
    clk <= '1'; wait for 1 ns; report "next edge rd " & integer'image(rd);
    clk <= '0'; wa <= 3; wd <= 80; wait for 1 ns; clk <= '1'; wait for 0 fs; wait for 0 fs; wait for 0 fs;
    report "two deltas after edge 3 rd " & integer'image(rd);
    wait;
  end process;
end;

entity twowrites is end;
architecture t of twowrites is
  signal clk : bit := '0'; signal a1 : integer := 0; signal a2 : integer := 2; signal sum : integer := 0;
begin
  u : entity work.ramtwice port map (clk => clk, a1 => a1, a2 => a2, sum => sum);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "cells 0 and 2: " & integer'image(sum);
    clk <= '0'; a1 <= 3; a2 <= 3; wait for 1 ns; clk <= '1'; wait for 1 ns; report "cell 3 twice: " & integer'image(sum);
    clk <= '0'; a1 <= 2; a2 <= 1; wait for 1 ns; clk <= '1'; wait for 1 ns; report "cells 2 and 1: " & integer'image(sum);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity vectoraddress is end;
architecture t of vectoraddress is
  signal clk : bit := '0'; signal we : bit := '0'; signal a : unsigned(1 downto 0) := "10"; signal wd : unsigned(7 downto 0) := to_unsigned(200, 8);
  signal rd : unsigned(7 downto 0) := x"00"; signal after_a : unsigned(7 downto 0) := x"00";
begin
  u : entity work.ramvector port map (clk => clk, we => we, a => a, wd => wd, rd => rd, after_a => after_a);
  process begin
    wait for 1 ns; report "address 2: " & integer'image(to_integer(rd)) & " then " & integer'image(to_integer(after_a));
    a <= "11"; wait for 1 ns; report "address 3: " & integer'image(to_integer(rd)) & " then " & integer'image(to_integer(after_a));
    we <= '1'; clk <= '1'; wait for 1 ns; report "written: " & integer'image(to_integer(rd)) & " then " & integer'image(to_integer(after_a));
    clk <= '0'; we <= '0'; a <= "10"; wait for 1 ns; report "address 2: " & integer'image(to_integer(rd)) & " then " & integer'image(to_integer(after_a));
    wait;
  end process;
end;

entity romreads is end;
architecture t of romreads is
  signal clk : bit := '0'; signal a : integer := 3; signal now_q : integer := 0; signal registered : integer := 0;
begin
  u : entity work.rom port map (clk => clk, a => a, now_q => now_q, registered => registered);
  process begin
    report "at start now " & integer'image(now_q) & " registered " & integer'image(registered);
    wait for 0 fs; report "one delta later now " & integer'image(now_q) & " registered " & integer'image(registered);
    wait for 1 ns; a <= 2; clk <= '1';
    wait for 0 fs; report "at the edge now " & integer'image(now_q) & " registered " & integer'image(registered);
    wait for 0 fs; report "one delta later now " & integer'image(now_q) & " registered " & integer'image(registered);
    wait for 0 fs; report "two deltas later now " & integer'image(now_q) & " registered " & integer'image(registered);
    wait for 1 ns; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 0 fs; a <= 0;
    wait for 1 ns; report "address a delta late now " & integer'image(now_q) & " registered " & integer'image(registered);
    wait;
  end process;
end;

use work.memory.all;
entity ramvariable is port (clk : in bit; we : in bit; wa : in integer; wd : in integer; ra : in integer; rd : out integer := 0); end;
architecture a of ramvariable is
  signal r : integer := 0;
begin
  process (clk)
    variable mem : ints := (10, 11, 12, 13);
  begin
    if clk'event and clk = '1' then
      if we = '1' then mem(wa) := wd; end if;
      r <= mem(ra);
    end if;
  end process;
  rd <= r;
end;

entity readvariable is end;
architecture t of readvariable is
  signal clk : bit := '0'; signal we : bit := '1'; signal wa : integer := 2; signal wd : integer := 50;
  signal ra : integer := 2; signal rd : integer := 0;
begin
  u : entity work.ramvariable port map (clk => clk, we => we, wa => wa, wd => wd, ra => ra, rd => rd);
  process begin
    wait for 1 ns; report "before rd " & integer'image(rd);
    clk <= '1'; wait for 0 fs; wait for 0 fs; report "one delta after the edge rd " & integer'image(rd);
    wait for 0 fs; report "two deltas after the edge rd " & integer'image(rd);
    wait for 1 ns; clk <= '0'; we <= '0'; ra <= 3; wait for 1 ns; clk <= '1'; wait for 1 ns; report "another cell rd " & integer'image(rd);
    clk <= '0'; ra <= 2; wait for 1 ns; clk <= '1'; wait for 1 ns; report "the written cell rd " & integer'image(rd);
    wait;
  end process;
end;

use work.memory.all;
entity fifo is port (clk : in bit; push : in bit; pop : in bit; din : in integer; dout : out integer := 0; count : out integer := 0; empty : out bit := '0'; full : out bit := '0'); end;
architecture a of fifo is
  signal mem : ints := (0, 0, 0, 0); signal wp : integer := 0; signal rp : integer := 0; signal n : integer := 0;
begin
  process (clk) begin
    if clk'event and clk = '1' then
      if push = '1' and n < 4 then mem(wp) <= din; wp <= (wp + 1) mod 4; end if;
      if pop = '1' and n > 0 then rp <= (rp + 1) mod 4; end if;
      if push = '1' and n < 4 and not (pop = '1' and n > 0) then n <= n + 1;
      elsif pop = '1' and n > 0 and not (push = '1' and n < 4) then n <= n - 1; end if;
    end if;
  end process;
  dout <= mem(rp); count <= n;
  empty <= '1' when n = 0 else '0';
  full <= '1' when n = 4 else '0';
end;

entity fifowalk is end;
architecture t of fifowalk is
  signal clk : bit := '0'; signal push : bit := '1'; signal pop : bit := '0'; signal din : integer := 11;
  signal dout : integer := 0; signal count : integer := 0; signal empty : bit := '0'; signal full : bit := '0';
  impure function img return string is
  begin return "dout " & integer'image(dout) & " count " & integer'image(count) & " empty " & bit'image(empty); end;
begin
  u : entity work.fifo port map (clk => clk, push => push, pop => pop, din => din, dout => dout, count => count, empty => empty, full => full);
  process begin
    wait for 1 ns; report "start " & img & " full " & bit'image(full);
    for i in 1 to 5 loop clk <= '1'; wait for 1 ns; clk <= '0'; din <= din + 11; wait for 1 ns; end loop;
    report "five pushes " & img & " full " & bit'image(full);
    pop <= '1'; clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns;
    report "push and pop when full " & img & " full " & bit'image(full);
    clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns;
    report "push and pop " & img & " full " & bit'image(full);
    push <= '0';
    for i in 1 to 5 loop clk <= '1'; wait for 1 ns; clk <= '0'; wait for 1 ns; report "pop " & img; end loop;
    wait;
  end process;
end;

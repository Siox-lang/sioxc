-- The twin of logic_inout.siox: inout ports of std_logic, two entities sharing a wire.
library ieee; use ieee.std_logic_1164.all;
package logic_inout_p is
  function img (s : std_ulogic) return string;
end package;
package body logic_inout_p is
  function img (s : std_ulogic) return string is begin return std_ulogic'image(s); end;
end package body;

library ieee; use ieee.std_logic_1164.all;
entity pad is port (drive, en : in std_logic; pin : inout std_logic; sensed : out std_logic); end;
architecture x of pad is begin
  pin <= drive when en = '1' else 'Z';
  sensed <= pin;
end;

library ieee; use ieee.std_logic_1164.all;
entity wrapped is port (drive, en : in std_logic; pin : inout std_logic; sensed : out std_logic); end;
architecture x of wrapped is begin
  p : entity work.pad port map (drive => drive, en => en, pin => pin, sensed => sensed);
end;

library ieee; use ieee.std_logic_1164.all;
entity twopads is port (da, ea, db, eb : in std_logic; sa, sb, level : out std_logic); end;
architecture x of twopads is
  signal wire : std_logic := 'Z';
begin
  a : entity work.pad port map (drive => da, en => ea, pin => wire, sensed => sa);
  b : entity work.pad port map (drive => db, en => eb, pin => wire, sensed => sb);
  level <= wire;
end;

library ieee; use ieee.std_logic_1164.all;
entity deeppads is port (da, ea, db, eb : in std_logic; sa, sb, level : out std_logic); end;
architecture x of deeppads is
  signal wire : std_logic := 'Z';
begin
  a : entity work.wrapped port map (drive => da, en => ea, pin => wire, sensed => sa);
  b : entity work.pad port map (drive => db, en => eb, pin => wire, sensed => sb);
  level <= wire;
end;

library ieee; use ieee.std_logic_1164.all;
entity pulledpads is port (da, ea, db, eb : in std_logic; sa, sb : out std_logic); end;
architecture x of pulledpads is
  signal wire : std_logic := 'Z';
begin
  a : entity work.pad port map (drive => da, en => ea, pin => wire, sensed => sa);
  b : entity work.pad port map (drive => db, en => eb, pin => wire, sensed => sb);
  wire <= 'H';
end;

library ieee; use ieee.std_logic_1164.all;
entity drain is port (low : in std_logic; pin : inout std_logic; level : out std_logic); end;
architecture x of drain is begin
  pin <= '0' when low = '1' else 'Z';
  level <= to_x01(pin);
end;

library ieee; use ieee.std_logic_1164.all;
entity wiredand is port (la, lb : in std_logic; ra, rb : out std_logic); end;
architecture x of wiredand is
  signal wire : std_logic := 'Z';
begin
  a : entity work.drain port map (low => la, pin => wire, level => ra);
  b : entity work.drain port map (low => lb, pin => wire, level => rb);
  wire <= 'H';
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity widepad is port (drive : in unsigned(3 downto 0); en : in std_logic; pins : inout unsigned(3 downto 0); sensed : out unsigned(3 downto 0)); end;
architecture x of widepad is begin
  pins <= drive when en = '1' else "ZZZZ";
  sensed <= pins;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity widepads is port (da : in unsigned(3 downto 0); ea : in std_logic; db : in unsigned(3 downto 0); eb : in std_logic; sa, sb : out unsigned(3 downto 0)); end;
architecture x of widepads is
  signal wires : unsigned(3 downto 0) := "ZZZZ";
begin
  a : entity work.widepad port map (drive => da, en => ea, pins => wires, sensed => sa);
  b : entity work.widepad port map (drive => db, en => eb, pins => wires, sensed => sb);
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_inout_p.all;
entity taketurns is end;
architecture t of taketurns is
  signal da : std_logic := '1'; signal ea : std_logic := '0'; signal db : std_logic := '0'; signal eb : std_logic := '0';
  signal sa : std_logic := 'Z'; signal sb : std_logic := 'Z'; signal wire : std_logic := 'Z';
begin
  u : entity work.twopads port map (da => da, ea => ea, db => db, eb => eb, sa => sa, sb => sb, level => wire);
  process begin
    wait for 1 ns; report "none drives: wire " & img(wire) & " a reads " & img(sa) & " b reads " & img(sb);
    ea <= '1'; wait for 0 fs; report "a enabled, a delta later: wire " & img(wire) & " b reads " & img(sb);
    wait for 0 fs; report "two later: wire " & img(wire) & " b reads " & img(sb);
    wait for 0 fs; report "three later: wire " & img(wire) & " b reads " & img(sb);
    wait for 1 ns; ea <= '0'; eb <= '1'; wait for 1 ns; report "b drives: wire " & img(wire) & " a reads " & img(sa) & " b reads " & img(sb);
    db <= 'H'; wait for 1 ns; report "b drives 'H': wire " & img(wire) & " a reads " & img(sa);
    eb <= '0'; wait for 1 ns; report "released: wire " & img(wire) & " a reads " & img(sa) & " b reads " & img(sb);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_inout_p.all;
entity readback is end;
architecture t of readback is
  signal da : std_logic := '1'; signal ea : std_logic := '1'; signal db : std_logic := '0'; signal eb : std_logic := '0';
  signal sa : std_logic := 'Z'; signal sb : std_logic := 'Z'; signal wire : std_logic := 'Z';
begin
  u : entity work.twopads port map (da => da, ea => ea, db => db, eb => eb, sa => sa, sb => sb, level => wire);
  process begin
    wait for 1 ns; report "a alone: wire " & img(wire) & " a reads " & img(sa);
    eb <= '1'; wait for 1 ns; report "against '0': wire " & img(wire) & " a reads " & img(sa) & " b reads " & img(sb);
    db <= 'L'; wait for 1 ns; report "against 'L': wire " & img(wire) & " a reads " & img(sa) & " b reads " & img(sb);
    db <= 'U'; wait for 1 ns; report "against 'U': wire " & img(wire) & " a reads " & img(sa);
    db <= '-'; wait for 1 ns; report "against '-': wire " & img(wire) & " a reads " & img(sa);
    db <= '1'; wait for 1 ns; report "both '1': wire " & img(wire) & " a reads " & img(sa);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_inout_p.all;
entity throughhierarchy is end;
architecture t of throughhierarchy is
  signal da : std_logic := '1'; signal ea : std_logic := '0'; signal db : std_logic := '0'; signal eb : std_logic := '0';
  signal sa : std_logic := 'Z'; signal sb : std_logic := 'Z'; signal wire : std_logic := 'Z';
begin
  u : entity work.deeppads port map (da => da, ea => ea, db => db, eb => eb, sa => sa, sb => sb, level => wire);
  process begin
    wait for 1 ns; report "none drives: wire " & img(wire) & " a reads " & img(sa) & " b reads " & img(sb);
    ea <= '1'; wait for 1 ns; report "the wrapped pad drives: wire " & img(wire) & " b reads " & img(sb);
    eb <= '1'; wait for 1 ns; report "both drive: wire " & img(wire) & " a reads " & img(sa) & " b reads " & img(sb);
    ea <= '0'; wait for 1 ns; report "the plain pad drives: wire " & img(wire) & " a reads " & img(sa);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_inout_p.all;
entity pulledpin is end;
architecture t of pulledpin is
  signal da : std_logic := '0'; signal ea : std_logic := '0'; signal db : std_logic := '1'; signal eb : std_logic := '0';
  signal sa : std_logic := 'Z'; signal sb : std_logic := 'Z';
begin
  u : entity work.pulledpads port map (da => da, ea => ea, db => db, eb => eb, sa => sa, sb => sb);
  process begin
    wait for 1 ns; report "released: a reads " & img(sa) & " b reads " & img(sb);
    ea <= '1'; wait for 1 ns; report "a pulls low: a reads " & img(sa) & " b reads " & img(sb);
    eb <= '1'; wait for 1 ns; report "b drives '1' against it: a reads " & img(sa) & " b reads " & img(sb);
    ea <= '0'; wait for 1 ns; report "b alone: a reads " & img(sa) & " b reads " & img(sb);
    eb <= '0'; wait for 1 ns; report "released again: a reads " & img(sa) & " b reads " & img(sb);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all; use work.logic_inout_p.all;
entity widebus is end;
architecture t of widebus is
  signal da : unsigned(3 downto 0) := "0101"; signal ea : std_logic := '0'; signal db : unsigned(3 downto 0) := "0011"; signal eb : std_logic := '0';
  signal sa : unsigned(3 downto 0) := "ZZZZ"; signal sb : unsigned(3 downto 0) := "ZZZZ";
begin
  u : entity work.widepads port map (da => da, ea => ea, db => db, eb => eb, sa => sa, sb => sb);
  process begin
    wait for 1 ns; report "none drives: " & img(sa(3)) & " " & img(sa(2)) & " " & img(sa(1)) & " " & img(sa(0));
    ea <= '1'; wait for 1 ns; report "a drives: b reads " & img(sb(3)) & " " & img(sb(2)) & " " & img(sb(1)) & " " & img(sb(0));
    eb <= '1'; wait for 1 ns; report "both drive: a reads " & img(sa(3)) & " " & img(sa(2)) & " " & img(sa(1)) & " " & img(sa(0));
    da <= "ZZLH"; wait for 1 ns; report "a weak or released: " & img(sa(3)) & " " & img(sa(2)) & " " & img(sa(1)) & " " & img(sa(0));
    ea <= '0'; eb <= '0'; wait for 1 ns; report "released: " & img(sb(3)) & " " & img(sb(2)) & " " & img(sb(1)) & " " & img(sb(0));
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use work.logic_inout_p.all;
entity opendrain is end;
architecture t of opendrain is
  signal la : std_logic := '0'; signal lb : std_logic := '0'; signal ra : std_logic := 'Z'; signal rb : std_logic := 'Z';
begin
  u : entity work.wiredand port map (la => la, lb => lb, ra => ra, rb => rb);
  process begin
    wait for 1 ns; report "none pulls: a reads " & img(ra) & " b reads " & img(rb);
    la <= '1'; wait for 1 ns; report "a pulls: a reads " & img(ra) & " b reads " & img(rb);
    lb <= '1'; wait for 1 ns; report "both pull: a reads " & img(ra) & " b reads " & img(rb);
    la <= '0'; wait for 1 ns; report "b pulls: a reads " & img(ra) & " b reads " & img(rb);
    lb <= 'X'; wait for 1 ns; report "b's request is 'X': a reads " & img(ra) & " b reads " & img(rb);
    wait;
  end process;
end;

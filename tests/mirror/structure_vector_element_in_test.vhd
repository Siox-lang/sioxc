-- A port of an instance in a testbench connected to one element of a vector, in and out.
entity buf is port (a : in bit; y : out bit := '0'); end;
architecture a of buf is begin y <= a; end;

library ieee; use ieee.std_logic_1164.all;
entity lbuf is port (a : in std_logic; y : out std_logic); end;
architecture a of lbuf is begin y <= a; end;

entity elemin is end;
architecture t of elemin is
  signal v : bit_vector(0 to 3) := "0000"; signal y : bit := '0';
begin
  u : entity work.buf port map (a => v(2), y => y);
  process begin
    wait for 1 ns; v(1) <= '1';
    wait for 0 fs; wait for 0 fs; report "another element: y " & bit'image(y);
    v(2) <= '1'; report "written y " & bit'image(y);
    wait for 0 fs; report "w1 y " & bit'image(y);
    wait for 0 fs; report "w2 y " & bit'image(y);
    wait;
  end process;
end;

entity elemout is end;
architecture t of elemout is
  signal a : bit := '0'; signal w : bit_vector(0 to 3) := "0000";
  function img(x : bit_vector(0 to 3)) return string is begin
    return bit'image(x(0)) & " " & bit'image(x(1)) & " " & bit'image(x(2)) & " " & bit'image(x(3));
  end;
begin
  u : entity work.buf port map (a => a, y => w(1));
  process begin
    wait for 1 ns; a <= '1'; report "written " & img(w);
    wait for 0 fs; report "w1 " & img(w);
    wait for 0 fs; report "w2 " & img(w);
    a <= '0';
    wait for 1 ns; report "back " & img(w);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity logicelem is end;
architecture t of logicelem is
  signal v : std_logic_vector(0 to 3) := "0000";
  function img(x : std_logic_vector(0 to 3)) return string is begin
    return std_logic'image(x(0)) & " " & std_logic'image(x(1)) & " " & std_logic'image(x(2)) & " " & std_logic'image(x(3));
  end;
begin
  u : entity work.lbuf port map (a => v(3), y => v(0));
  process begin
    wait for 1 ns; report "start " & img(v);
    v(3) <= 'Z';
    wait for 0 fs; report "w1 " & img(v);
    wait for 0 fs; report "w2 " & img(v);
    wait for 0 fs; report "w3 " & img(v);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity numberelem is end;
architecture t of numberelem is
  signal n : unsigned(3 downto 0) := "0000"; signal y : std_logic;
begin
  u : entity work.lbuf port map (a => n(3), y => y);
  process begin
    wait for 1 ns; n <= to_unsigned(7, 4);
    wait for 1 ns; report "7: y " & std_logic'image(y);
    n <= to_unsigned(8, 4); report "written y " & std_logic'image(y);
    wait for 0 fs; report "w1 y " & std_logic'image(y);
    wait for 0 fs; report "w2 y " & std_logic'image(y);
    wait;
  end process;
end;

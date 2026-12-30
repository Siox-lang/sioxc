library ieee; use ieee.std_logic_1164.all;
entity leaf is port (b : in bit; y : out bit); end entity;
architecture rtl of leaf is begin y <= b; end architecture;

entity pair is port (w : in bit_vector(0 to 1); left, right : out bit); end entity;
architecture rtl of pair is begin left <= w(0); right <= w(1); end architecture;

library ieee; use ieee.std_logic_1164.all;
entity source is port (l : in std_logic; v : in std_logic_vector(0 to 1);
  y : out std_logic; w : out std_logic_vector(0 to 1)); end entity;
architecture rtl of source is begin y <= l; w <= v; end architecture;

library ieee; use ieee.std_logic_1164.all;
entity middle is port (l : in std_logic; v : in std_logic_vector(0 to 1);
  whole, element, left, right, back : out bit; both : out bit_vector(0 to 1)); end entity;
architecture rtl of middle is
  signal vb : bit_vector(0 to 1);
  signal y : std_logic;
  signal w : std_logic_vector(0 to 1);
begin
  vb <= to_bitvector(v);
  a : entity work.leaf port map (b => to_bit(l), y => whole);
  b : entity work.leaf port map (b => to_bit(v(1)), y => element);
  c : entity work.pair port map (w => vb, left => left, right => right);
  d : entity work.source port map (l => l, v => v, y => y, w => w);
  back <= to_bit(y);
  both <= to_bitvector(w);
end architecture;

library ieee; use ieee.std_logic_1164.all;
entity ports is end entity;
architecture test of ports is
  signal l : std_logic;
  signal v : std_logic_vector(0 to 1);
  signal vb : bit_vector(0 to 1);
  signal whole, element, left, right, back, top, first, second : bit;
  signal both : bit_vector(0 to 1);
begin
  vb <= to_bitvector(v);
  m : entity work.middle port map (l, v, whole, element, left, right, back, both);
  n : entity work.leaf port map (b => to_bit(l), y => top);
  o : entity work.pair port map (w => vb, left => first, right => second);
  p : process
    procedure show(name : string) is
      function s(b : bit) return string is begin return " '" & to_string(b) & "'"; end function;
    begin
      report name & s(whole) & s(element) & s(left) & s(right) & s(back)
        & s(both(0)) & s(both(1)) & s(top) & s(first) & s(second);
    end procedure;
  begin
    wait for 1 ns; show("U");
    l <= 'X'; v <= "ZX"; wait for 1 ns; show("X");
    l <= 'H'; v <= "LH"; wait for 1 ns; show("H");
    l <= '1'; v <= "W-"; wait for 1 ns; show("1");
    l <= '0'; v <= "10"; wait for 1 ns; show("0");
    wait;
  end process;
end architecture;

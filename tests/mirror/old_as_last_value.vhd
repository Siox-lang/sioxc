entity watch is
  port (d : in integer; b : in bit; t : in bit; seen : out integer := 0; was : out bit := '0');
end;
architecture a of watch is begin
  process (t) begin
    if t'event then seen <= d'last_value; was <= b'last_value; end if;
  end process;
end;

entity kept is end;
architecture t of kept is
  signal a : integer := 1; signal t : integer := 0;
begin
  process begin
    wait for 1 ns; a <= 2; wait for 1 ns; t <= 1; wait for 1 ns; a <= 5; wait for 1 ns; t <= 2; wait;
  end process;
  process begin
    report "at first old " & integer'image(a'last_value);
    wait on a; report "at the change old " & integer'image(a'last_value);
    wait on t; report "a time later old " & integer'image(a'last_value);
    wait on a; report "at the next change old " & integer'image(a'last_value);
    wait on t; report "a time later old " & integer'image(a'last_value);
    wait;
  end process;
end;

entity design is end;
architecture t of design is
  signal d : integer := 0; signal b : bit := '0'; signal t : bit := '0';
  signal seen : integer := 0; signal was : bit := '0';
begin
  u : entity work.watch port map (d => d, b => b, t => t, seen => seen, was => was);
  process begin
    wait for 1 ns; d <= 4; b <= '1';
    wait for 1 ns; t <= '1';
    wait for 1 ns; report "in the design old " & integer'image(seen) & " " & bit'image(was);
    d <= 9; b <= '0';
    wait for 1 ns; t <= '0';
    wait for 1 ns; report "after the next change old " & integer'image(seen) & " " & bit'image(was);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity watchvector is
  port (v : in std_logic_vector(3 downto 0); t : in bit;
        seen : out std_logic_vector(3 downto 0) := "0000");
end;
architecture a of watchvector is begin
  process (t) begin if t'event then seen <= v'last_value; end if; end process;
end;

library ieee; use ieee.std_logic_1164.all;
entity vector is end;
architecture t of vector is
  signal v : std_logic_vector(3 downto 0) := "0000"; signal t : bit := '0';
  signal seen : std_logic_vector(3 downto 0) := "0000";
  function show (s : std_logic_vector(3 downto 0)) return string is begin
    return std_logic'image(s(3)) & std_logic'image(s(2)) & std_logic'image(s(1)) & std_logic'image(s(0));
  end;
begin
  u : entity work.watchvector port map (v => v, t => t, seen => seen);
  process begin
    wait for 1 ns; v <= "0001";
    wait for 1 ns; v <= "00X1";
    wait for 1 ns; t <= '1';
    wait for 1 ns; report "with a metavalue old " & show(seen);
    v <= "0011";
    wait for 1 ns; t <= '0';
    wait for 1 ns; report "without it again old " & show(seen);
    wait;
  end process;
  process begin
    wait on t; report "in the test old " & show(v'last_value);
    wait;
  end process;
end;

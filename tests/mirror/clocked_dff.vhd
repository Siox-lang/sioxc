-- The D register: what its output holds at the clock edge and one and two
-- delta cycles later, which data it takes when the data changes around the
-- edge, rising and falling edge registers, one on every change of the clock,
-- and two registers in a ring.
entity reg is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of reg is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= d; end if; end process;
  q <= r;
end;

entity regfall is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of regfall is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '0' then r <= d; end if; end process;
  q <= r;
end;

entity regout is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of regout is
begin
  process (clk) begin if clk'event and clk = '1' then q <= d; end if; end process;
end;

entity bothedges is port (clk : in bit; d : in integer; up : out integer := 0; down : out integer := 0); end;
architecture a of bothedges is
  signal r : integer := 0; signal f : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= d; end if; end process;
  process (clk) begin if clk'event and clk = '0' then f <= r; end if; end process;
  up <= r; down <= f;
end;

entity regany is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of regany is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event then r <= d; end if; end process;
  q <= r;
end;

entity regplus is port (clk : in bit; d : in integer; q : out integer := 0; y : out integer := 0); end;
architecture a of regplus is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= d; end if; end process;
  q <= r; y <= r + 100;
end;

entity atedge is end;
architecture t of atedge is
  signal clk : bit := '0'; signal d : integer := 7; signal q : integer := 0;
begin
  u : entity work.reg port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; report "before the edge clk " & bit'image(clk) & " q " & integer'image(q);
    clk <= '1'; report "clock written clk " & bit'image(clk) & " q " & integer'image(q);
    wait for 0 fs; report "at the edge clk " & bit'image(clk) & " q " & integer'image(q);
    wait for 0 fs; report "one delta later q " & integer'image(q);
    wait for 0 fs; report "two deltas later q " & integer'image(q);
    wait for 1 ns; report "settled q " & integer'image(q);
    wait;
  end process;
end;

entity samedelta is end;
architecture t of samedelta is
  signal clk : bit := '0'; signal d : integer := 1; signal q : integer := 0;
begin
  u : entity work.reg port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; d <= 2; clk <= '1';
    wait for 0 fs; report "at the edge d " & integer'image(d) & " q " & integer'image(q);
    wait for 0 fs; report "one delta later q " & integer'image(q);
    wait for 0 fs; report "two deltas later q " & integer'image(q);
    clk <= '0'; wait for 1 ns; clk <= '1'; d <= 3;
    wait for 1 ns; report "second edge q " & integer'image(q);
    wait;
  end process;
end;

entity deltabefore is end;
architecture t of deltabefore is
  signal clk : bit := '0'; signal d : integer := 1; signal q : integer := 0;
begin
  u : entity work.reg port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; d <= 2;
    wait for 0 fs; clk <= '1'; report "data changed d " & integer'image(d) & " q " & integer'image(q);
    wait for 0 fs; report "at the edge d " & integer'image(d) & " q " & integer'image(q);
    wait for 0 fs; report "one delta later q " & integer'image(q);
    wait for 0 fs; report "two deltas later q " & integer'image(q);
    wait;
  end process;
end;

entity deltaafter is end;
architecture t of deltaafter is
  signal clk : bit := '0'; signal d : integer := 1; signal q : integer := 0;
begin
  u : entity work.reg port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1';
    wait for 0 fs; d <= 2; report "at the edge d " & integer'image(d) & " q " & integer'image(q);
    wait for 0 fs; report "one delta later d " & integer'image(d) & " q " & integer'image(q);
    wait for 0 fs; report "two deltas later q " & integer'image(q);
    wait for 1 ns; report "settled q " & integer'image(q);
    wait;
  end process;
end;

entity falling is end;
architecture t of falling is
  signal clk : bit := '1'; signal d : integer := 4; signal q : integer := 0;
begin
  u : entity work.regfall port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; report "before the fall q " & integer'image(q);
    clk <= '0';
    wait for 0 fs; report "at the fall q " & integer'image(q);
    wait for 0 fs; report "one delta later q " & integer'image(q);
    wait for 0 fs; report "two deltas later q " & integer'image(q);
    wait for 1 ns; d <= 5; clk <= '1';
    wait for 1 ns; report "after the rise q " & integer'image(q);
    wait;
  end process;
end;

entity twoedges is end;
architecture t of twoedges is
  signal clk : bit := '0'; signal d : integer := 5; signal up : integer := 0; signal down : integer := 0;
begin
  u : entity work.bothedges port map (clk => clk, d => d, up => up, down => down);
  process begin
    wait for 1 ns; clk <= '1';
    wait for 1 ns; report "after the rise up " & integer'image(up) & " down " & integer'image(down);
    d <= 6; clk <= '0';
    wait for 1 ns; report "after the fall up " & integer'image(up) & " down " & integer'image(down);
    clk <= '1';
    wait for 1 ns; report "after the next rise up " & integer'image(up) & " down " & integer'image(down);
    clk <= '0';
    wait for 0 fs; wait for 0 fs; report "a delta after the fall up " & integer'image(up) & " down " & integer'image(down);
    wait;
  end process;
end;

entity anychange is end;
architecture t of anychange is
  signal clk : bit := '0'; signal d : integer := 1; signal q : integer := 0;
begin
  u : entity work.regany port map (clk => clk, d => d, q => q);
  process begin
    report "at start q " & integer'image(q);
    wait for 1 ns; report "no change yet q " & integer'image(q);
    clk <= '1'; wait for 1 ns; report "after the rise q " & integer'image(q);
    d <= 2; clk <= '0'; wait for 1 ns; report "after the fall q " & integer'image(q);
    d <= 3; clk <= '0'; wait for 1 ns; report "written but unchanged q " & integer'image(q);
    wait;
  end process;
end;

entity follows is end;
architecture t of follows is
  signal clk : bit := '0'; signal d : integer := 3; signal q : integer := 0; signal y : integer := 0;
begin
  u : entity work.regplus port map (clk => clk, d => d, q => q, y => y);
  process begin
    report "at start q " & integer'image(q) & " y " & integer'image(y);
    wait for 0 fs; report "a delta later q " & integer'image(q) & " y " & integer'image(y);
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "at the edge q " & integer'image(q) & " y " & integer'image(y);
    wait for 0 fs; report "one delta later q " & integer'image(q) & " y " & integer'image(y);
    wait for 0 fs; report "two deltas later q " & integer'image(q) & " y " & integer'image(y);
    wait for 0 fs; report "three deltas later q " & integer'image(q) & " y " & integer'image(y);
    wait;
  end process;
end;

entity direct is end;
architecture t of direct is
  signal clk : bit := '0'; signal d : integer := 9; signal q : integer := 0;
begin
  u : entity work.regout port map (clk => clk, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1';
    wait for 0 fs; report "at the edge q " & integer'image(q);
    wait for 0 fs; report "one delta later q " & integer'image(q);
    wait for 0 fs; report "two deltas later q " & integer'image(q);
    wait;
  end process;
end;

entity regone is port (clk : in bit; d : in integer; q : out integer := 0); end;
architecture a of regone is
  signal r : integer := 1;
begin
  process (clk) begin if clk'event and clk = '1' then r <= d + 1; end if; end process;
  q <= r;
end;

entity ring is end;
architecture t of ring is
  signal clk : bit := '0'; signal x : integer := 0; signal y : integer := 0;
begin
  a : entity work.regone port map (clk => clk, d => y, q => x);
  b : entity work.reg port map (clk => clk, d => x, q => y);
  process begin
    report "at start x " & integer'image(x) & " y " & integer'image(y);
    wait for 1 ns; report "after 1ns x " & integer'image(x) & " y " & integer'image(y);
    clk <= '1'; wait for 1 ns; report "after edge 1 x " & integer'image(x) & " y " & integer'image(y);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 2 x " & integer'image(x) & " y " & integer'image(y);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "after edge 3 x " & integer'image(x) & " y " & integer'image(y);
    wait;
  end process;
end;

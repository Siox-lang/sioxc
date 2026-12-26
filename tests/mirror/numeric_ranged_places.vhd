-- numeric: the twin of numeric_ranged_places.siox.
entity keep is port (clk : in bit; n : in integer; q : out integer := 0); end;
architecture a of keep is
  signal r : integer range 0 to 9 := 0;
begin
  process (clk) begin if clk'event and clk = '1' then r <= n; end if; end process;
  q <= r;
end;

entity clocked is end;
architecture t of clocked is
  signal clk : bit := '0'; signal n : integer := 5; signal q : integer := 0;
begin
  u : entity work.keep port map (clk => clk, n => n, q => q);
  process begin
    wait for 1 ns; report "q " & integer'image(q);
    clk <= '1';
    wait for 1 ns; report "q " & integer'image(q);
    n <= 10; clk <= '0';
    wait for 1 ns; report "n " & integer'image(n) & " q " & integer'image(q);
    clk <= '1'; report "edge written";
    wait for 1 ns; report "q " & integer'image(q);
    wait;
  end process;
end;

entity narrow is port (n : in integer; q : out integer range 0 to 9 := 0); end;
architecture a of narrow is begin q <= n + 0; end;

entity driven is end;
architecture t of driven is
  signal n : integer := 5; signal q : integer range 0 to 9 := 0;
begin
  u : entity work.narrow port map (n => n, q => q);
  process begin
    wait for 1 ns; report "q " & integer'image(q);
    n <= 9;
    wait for 1 ns; report "q " & integer'image(q);
    n <= 10; report "written n " & integer'image(n);
    wait for 1 ns; report "q " & integer'image(q);
    wait;
  end process;
end;

entity element is end;
architecture t of element is
  type digits is array (0 to 2) of integer range 0 to 9;
begin
  process
    variable xs : digits := (1, 2, 3); variable n : integer := 9;
  begin
    xs(1) := n; report "xs " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    n := 10; xs(0) := 4;
    report "before";
    xs(2) := n; report "xs " & integer'image(xs(0)) & " " & integer'image(xs(1)) & " " & integer'image(xs(2));
    wait;
  end process;
end;

entity fieldofvariable is end;
architecture t of fieldofvariable is
  type pixel is record x : integer range 0 to 9; y : integer range -4 to 3; end record;
begin
  process
    variable p : pixel := (x => 9, y => -4); variable n : integer := 3;
  begin
    p.y := n; report "p " & integer'image(p.x) & " " & integer'image(p.y);
    n := 4; p.x := 0;
    report "before";
    p.y := n; report "p " & integer'image(p.x) & " " & integer'image(p.y);
    wait;
  end process;
end;

entity fieldofsignal is end;
architecture t of fieldofsignal is
  type pixel is record x : integer range 0 to 9; y : integer range -4 to 3; end record;
  signal p : pixel := (x => 1, y => 0);
  signal seen : integer := 0;
begin
  process begin wait for 1 ns; seen <= p.x; wait; end process;
  process
    variable n : integer := 9;
  begin
    p.x <= n; report "written " & integer'image(p.x);
    wait for 0 fs; report "a delta later " & integer'image(p.x);
    n := 10;
    p.x <= n; report "written " & integer'image(p.x);
    wait for 0 fs; report "a delta later " & integer'image(p.x);
    wait;
  end process;
end;

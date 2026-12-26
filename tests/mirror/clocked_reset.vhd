-- Registers with an enable, a synchronous reset and an asynchronous reset:
-- when each acts, a reset released or asserted at the clock edge and a delta
-- cycle after it, a reset held from time zero, and set and reset priority.
entity regen is port (clk : in bit; en : in bit; d : in integer; q : out integer := 0); end;
architecture a of regen is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then if en = '1' then r <= d; end if; end if; end process;
  q <= r;
end;

entity regsync is port (clk : in bit; rst : in bit; d : in integer; q : out integer := 0); end;
architecture a of regsync is
  signal r : integer := 0;
begin
  process (clk) begin if clk'event and clk = '1' then if rst = '1' then r <= 0; else r <= d; end if; end if; end process;
  q <= r;
end;

entity regasync is port (clk : in bit; rst : in bit; d : in integer; q : out integer := 0); end;
architecture a of regasync is
  signal r : integer := 7;
begin
  process (clk, rst) begin if rst = '1' then r <= 0; elsif clk'event and clk = '1' then r <= d; end if; end process;
  q <= r;
end;

entity regsetreset is port (clk : in bit; rst : in bit; set : in bit; d : in integer; q : out integer := 0); end;
architecture a of regsetreset is
  signal r : integer := 7;
begin
  process (clk, rst, set) begin
    if rst = '1' then r <= 0; elsif set = '1' then r <= 99; elsif clk'event and clk = '1' then r <= d; end if;
  end process;
  q <= r;
end;

entity reglastwins is port (clk : in bit; rst : in bit; set : in bit; en : in bit; d : in integer; q : out integer := 0); end;
architecture a of reglastwins is
  signal r : integer := 7;
begin
  process (clk) begin
    if clk'event and clk = '1' then
      if en = '1' then r <= d; end if;
      if set = '1' then r <= 99; end if;
      if rst = '1' then r <= 0; end if;
    end if;
  end process;
  q <= r;
end;

entity enable is end;
architecture t of enable is
  signal clk : bit := '0'; signal en : bit := '0'; signal d : integer := 5; signal q : integer := 0;
begin
  u : entity work.regen port map (clk => clk, en => en, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "not enabled q " & integer'image(q);
    clk <= '0'; wait for 1 ns; en <= '1'; clk <= '1'; wait for 1 ns; report "enabled with the clock q " & integer'image(q);
    clk <= '0'; d <= 6; wait for 1 ns; clk <= '1';
    wait for 0 fs; en <= '0'; wait for 1 ns; report "dropped a delta later q " & integer'image(q);
    clk <= '0'; d <= 8; wait for 1 ns; clk <= '1'; wait for 1 ns; report "not enabled q " & integer'image(q);
    wait;
  end process;
end;

entity syncreset is end;
architecture t of syncreset is
  signal clk : bit := '0'; signal rst : bit := '0'; signal d : integer := 5; signal q : integer := 0;
begin
  u : entity work.regsync port map (clk => clk, rst => rst, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "loaded q " & integer'image(q);
    rst <= '1'; wait for 1 ns; report "reset asserted, no edge q " & integer'image(q);
    clk <= '0'; wait for 1 ns; report "falling edge q " & integer'image(q);
    clk <= '1'; wait for 0 fs; wait for 0 fs; report "one delta after the edge q " & integer'image(q);
    wait for 0 fs; report "two deltas after the edge q " & integer'image(q);
    wait for 1 ns; rst <= '0'; clk <= '0'; wait for 1 ns; report "released, no edge q " & integer'image(q);
    clk <= '1'; wait for 1 ns; report "next edge q " & integer'image(q);
    wait;
  end process;
end;

entity asyncreset is end;
architecture t of asyncreset is
  signal clk : bit := '0'; signal rst : bit := '0'; signal d : integer := 5; signal q : integer := 0;
begin
  u : entity work.regasync port map (clk => clk, rst => rst, d => d, q => q);
  process begin
    report "at start q " & integer'image(q);
    wait for 1 ns; report "after 1ns q " & integer'image(q);
    clk <= '1'; wait for 1 ns; report "loaded q " & integer'image(q);
    rst <= '1';
    wait for 0 fs; report "reset seen rst " & bit'image(rst) & " q " & integer'image(q);
    wait for 0 fs; report "one delta later q " & integer'image(q);
    wait for 0 fs; report "two deltas later q " & integer'image(q);
    wait for 1 ns; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge under reset q " & integer'image(q);
    wait;
  end process;
end;

entity releasenoedge is end;
architecture t of releasenoedge is
  signal clk : bit := '0'; signal rst : bit := '1'; signal d : integer := 5; signal q : integer := 0;
begin
  u : entity work.regasync port map (clk => clk, rst => rst, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "under reset, clock high q " & integer'image(q);
    rst <= '0'; wait for 1 ns; report "released, clock high q " & integer'image(q);
    clk <= '0'; wait for 1 ns; report "clock fell q " & integer'image(q);
    rst <= '1'; wait for 1 ns; rst <= '0'; wait for 1 ns; report "pulsed, clock low q " & integer'image(q);
    clk <= '1'; wait for 1 ns; report "rising edge q " & integer'image(q);
    wait;
  end process;
end;

entity releasedatedge is end;
architecture t of releasedatedge is
  signal clk : bit := '0'; signal rst : bit := '1'; signal d : integer := 5;
  signal qs : integer := 0; signal qa : integer := 0;
begin
  s : entity work.regsync port map (clk => clk, rst => rst, d => d, q => qs);
  a : entity work.regasync port map (clk => clk, rst => rst, d => d, q => qa);
  process begin
    wait for 1 ns; report "under reset sync " & integer'image(qs) & " async " & integer'image(qa);
    rst <= '0'; clk <= '1';
    wait for 0 fs; report "at the edge rst " & bit'image(rst) & " sync " & integer'image(qs) & " async " & integer'image(qa);
    wait for 0 fs; wait for 0 fs; report "two deltas later sync " & integer'image(qs) & " async " & integer'image(qa);
    wait;
  end process;
end;

entity assertedatedge is end;
architecture t of assertedatedge is
  signal clk : bit := '0'; signal rst : bit := '0'; signal d : integer := 5;
  signal qs : integer := 0; signal qa : integer := 0;
begin
  s : entity work.regsync port map (clk => clk, rst => rst, d => d, q => qs);
  a : entity work.regasync port map (clk => clk, rst => rst, d => d, q => qa);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "loaded sync " & integer'image(qs) & " async " & integer'image(qa);
    clk <= '0'; d <= 6; wait for 1 ns;
    rst <= '1'; clk <= '1';
    wait for 0 fs; wait for 0 fs; wait for 0 fs; report "two deltas later sync " & integer'image(qs) & " async " & integer'image(qa);
    wait;
  end process;
end;

entity assertedafteredge is end;
architecture t of assertedafteredge is
  signal clk : bit := '0'; signal rst : bit := '0'; signal d : integer := 5;
  signal qs : integer := 0; signal qa : integer := 0;
begin
  s : entity work.regsync port map (clk => clk, rst => rst, d => d, q => qs);
  a : entity work.regasync port map (clk => clk, rst => rst, d => d, q => qa);
  process begin
    wait for 1 ns; report "before sync " & integer'image(qs) & " async " & integer'image(qa);
    clk <= '1';
    wait for 0 fs; rst <= '1'; report "at the edge sync " & integer'image(qs) & " async " & integer'image(qa);
    wait for 0 fs; report "one delta later sync " & integer'image(qs) & " async " & integer'image(qa);
    wait for 0 fs; report "two deltas later sync " & integer'image(qs) & " async " & integer'image(qa);
    wait for 0 fs; report "three deltas later sync " & integer'image(qs) & " async " & integer'image(qa);
    wait for 1 ns; report "settled sync " & integer'image(qs) & " async " & integer'image(qa);
    wait;
  end process;
end;

entity heldatstart is end;
architecture t of heldatstart is
  signal clk : bit := '0'; signal rst : bit := '1'; signal d : integer := 5; signal q : integer := 7;
begin
  u : entity work.regasync port map (clk => clk, rst => rst, d => d, q => q);
  process begin
    report "at start q " & integer'image(q);
    wait for 0 fs; report "one delta later q " & integer'image(q);
    wait for 0 fs; report "two deltas later q " & integer'image(q);
    wait for 1 ns; report "after 1ns q " & integer'image(q);
    wait;
  end process;
end;

entity setorreset is end;
architecture t of setorreset is
  signal clk : bit := '0'; signal rst : bit := '1'; signal set : bit := '1'; signal d : integer := 5; signal q : integer := 7;
begin
  u : entity work.regsetreset port map (clk => clk, rst => rst, set => set, d => d, q => q);
  process begin
    wait for 1 ns; report "both on q " & integer'image(q);
    rst <= '0'; wait for 0 fs; wait for 0 fs; report "reset off, one delta q " & integer'image(q);
    wait for 0 fs; report "two deltas q " & integer'image(q);
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge under set q " & integer'image(q);
    set <= '0'; wait for 1 ns; report "set off q " & integer'image(q);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge q " & integer'image(q);
    set <= '1'; rst <= '1'; wait for 1 ns; report "both on again q " & integer'image(q);
    wait;
  end process;
end;

entity lastwins is end;
architecture t of lastwins is
  signal clk : bit := '0'; signal rst : bit := '0'; signal set : bit := '0'; signal en : bit := '0';
  signal d : integer := 5; signal q : integer := 7;
begin
  u : entity work.reglastwins port map (clk => clk, rst => rst, set => set, en => en, d => d, q => q);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "nothing on q " & integer'image(q);
    clk <= '0'; en <= '1'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "enable q " & integer'image(q);
    clk <= '0'; set <= '1'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "enable and set q " & integer'image(q);
    clk <= '0'; rst <= '1'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "all three q " & integer'image(q);
    clk <= '0'; rst <= '0'; set <= '0'; wait for 1 ns; report "all off, no edge q " & integer'image(q);
    clk <= '1'; wait for 1 ns; report "enable only q " & integer'image(q);
    wait;
  end process;
end;

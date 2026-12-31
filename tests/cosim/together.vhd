library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity twin is port (clk, d, e, enable : in std_logic; q, slow_q : out std_logic;
  both, sum : out unsigned(7 downto 0)); end entity;
architecture t of twin is
  signal slow : std_logic := '0'; signal seen, total : unsigned(7 downto 0) := x"00";
begin
  process (clk) begin
    if rising_edge(clk) and enable = '1' then q <= d; slow <= not slow; total <= total + 1; end if;
  end process;
  process (slow) begin if rising_edge(slow) then slow_q <= d xor e; end if; end process;
  process (d, e) begin if d'event and e'event then seen <= seen + 1; end if; end process;
  both <= seen; sum <= total + seen;
end architecture;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity tb is end entity;
architecture t of tb is
  signal clk, d, e : std_logic := '0'; signal enable : std_logic := '1';
  signal q, q_t, slow_q, slow_q_t : std_logic;
  signal both, both_t, sum, sum_t : unsigned(7 downto 0);
begin
  dut : entity work.together port map (clk, d, e, enable, q, slow_q, both, sum);
  tw : entity work.twin port map (clk, d, e, enable, q_t, slow_q_t, both_t, sum_t);
  -- The same in every delta cycle, so both change in the same one.
  process begin
    for delta in 1 to 12 loop
      assert q = q_t and slow_q = slow_q_t and to_string(both) = to_string(both_t) and to_string(sum) = to_string(sum_t)
        report "delta " & to_string(delta) & " q " & to_string(q) & to_string(q_t)
          & " slow_q " & to_string(slow_q) & to_string(slow_q_t) & " both " & to_string(both)
          & " " & to_string(both_t) & " sum " & to_string(sum) & " " & to_string(sum_t)
        severity failure;
      wait for 0 ns;
    end loop;
    wait for 1 ns;
    if now > 200 ns then wait; end if;
  end process;
  process begin
    for i in 0 to 199 loop
      -- With the clock, a delta cycle after it, or after all has settled.
      if i mod 4 = 0 then clk <= not clk; end if;
      if i mod 3 = 0 then d <= not d; end if;
      wait for 0 ns;
      if i mod 5 = 0 then e <= not e; end if;
      if i mod 7 = 0 then d <= not d; end if;
      if i mod 6 = 1 then clk <= not clk; end if;
      if i mod 50 = 49 then enable <= not enable; end if;
      wait for 1 ns;
    end loop;
    report "both " & to_string(both) & " sum " & to_string(sum);
    wait;
  end process;
end architecture;

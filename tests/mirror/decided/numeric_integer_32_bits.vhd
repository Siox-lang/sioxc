-- open (numeric): the range of `integer`.
-- Siox's `integer` has 64 bits (`integer::high` is 9223372036854775807). NVC's has 32 as the harness
-- runs it (--std=2008: integer'high is 2147483647); with --std=2019 NVC has 64 bits as well.
-- Siox reports: PastHigh `high 2147483647`, `past 2147483648`, ok. Product `before`,
--   `product halved twice 1`, ok. NegatedLow `low -2147483648`, `negated 2147483648`, ok.
--   WideVector `31 ones 2147483647`, `bit 31 alone 2147483648`, ok.
-- NVC reports: the first line of each, then failed: `result of 2147483647 + 1 cannot be represented
--   as INTEGER` and the like, at the operation that leaves 32 bits.
entity pasthigh is end;
architecture t of pasthigh is begin
  process
    variable a : integer := 2147483647;
  begin
    report "high " & integer'image(a);
    a := a + 1;
    report "past " & integer'image(a);
    wait;
  end process;
end;

entity product is end;
architecture t of product is begin
  process
    variable a : integer := 65536; variable b : integer := 65536;
  begin
    report "before";
    report "product halved twice " & integer'image(a * b / b / b);
    wait;
  end process;
end;

entity negatedlow is end;
architecture t of negatedlow is begin
  process
    variable a : integer := -2147483647; variable b : integer := a - 1;
  begin
    report "low " & integer'image(b);
    report "negated " & integer'image(-b);
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity widevector is end;
architecture t of widevector is begin
  process
    variable w : unsigned(31 downto 0) := x"7FFFFFFF";
  begin
    report "31 ones " & integer'image(to_integer(w));
    w := w + 1;
    report "bit 31 alone " & integer'image(to_integer(w));
    wait;
  end process;
end;

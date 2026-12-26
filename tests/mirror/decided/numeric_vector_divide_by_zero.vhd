-- open (numeric): division of a vector by zero.
-- Siox reports: `before`, failed, in both tests: the run stops at the division.
-- NVC reports: `before`, `after`, failed, in both: numeric_std reports `DIV, MOD, or REM by zero`
--   with severity error and goes on (the result is all 'X'); the run ends with an error status.
-- Both end as failed; what differs is that VHDL runs the statements after the division.
library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity unsignedbyzero is end;
architecture t of unsignedbyzero is begin
  process
    variable a : unsigned(7 downto 0) := to_unsigned(200, 8); variable z : unsigned(7 downto 0) := to_unsigned(0, 8);
    variable q : unsigned(7 downto 0);
  begin
    report "before";
    q := a / z;
    report "after";
    wait;
  end process;
end;

library ieee; use ieee.std_logic_1164.all; use ieee.numeric_std.all;
entity signedremainder is end;
architecture t of signedremainder is begin
  process
    variable a : signed(7 downto 0) := to_signed(-100, 8); variable z : signed(7 downto 0) := to_signed(0, 8);
    variable q : signed(7 downto 0);
  begin
    report "before";
    q := a rem z;
    report "after";
    wait;
  end process;
end;

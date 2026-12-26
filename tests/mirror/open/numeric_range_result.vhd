-- open (numeric): the result subtype of a function. NVC is the lenient one.
-- Siox reports: `narrow 9`, `before`, failed (-1 is outside 0..9).
-- NVC reports: `narrow 9`, `before`, `narrow -1`, ok. NVC 1.23.1 does not check what a function
--   returns against its result subtype (not with `return x + 0;` either, nor when the result is
--   assigned to a variable of that subtype, which then holds -1). My reading: the check is required.
entity returned is end;
architecture t of returned is
  subtype digit_t is integer range 0 to 9;
  function narrow (x : integer) return digit_t is begin return x; end;
begin
  process
    variable n : integer := 9; variable r : integer := 0;
  begin
    r := narrow(n); report "narrow " & integer'image(r);
    n := -1;
    report "before";
    r := narrow(n); report "narrow " & integer'image(r);
    wait;
  end process;
end;

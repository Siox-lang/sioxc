-- open (numeric): a chain of nand or nor. Siox takes what VHDL rejects.
-- Siox reports: `t nand t nand f = true`, `f nor f nor f = false`, `f nor f and f = true`, ok.
-- NVC does not analyse: `unexpected nand while parsing ...`, `unexpected nor ...`, `unexpected and ...`.
-- In VHDL nand and nor are not associative and need parentheses.
entity chained is end;
architecture t of chained is begin
  process
    variable t : boolean := true; variable f : boolean := false;
  begin
    report "t nand t nand f = " & boolean'image(t nand t nand f);
    report "f nor f nor f = " & boolean'image(f nor f nor f);
    report "f nor f and f = " & boolean'image(f nor f and f);
    wait;
  end process;
end;

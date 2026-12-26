-- open (numeric): a real literal with an exponent. Siox rejects what VHDL accepts.
-- Siox does not build: `error[E-P001]: unknown literal suffix `e3`` and `unknown literal suffix `e``.
-- NVC reports: `values 1500 0.25`, ok.
entity exponent is end;
architecture t of exponent is begin
  process
    variable a : real := 1.5e3; variable b : real := 2.5e-1;
  begin
    report "values " & real'image(a) & " " & real'image(b);
    wait;
  end process;
end;

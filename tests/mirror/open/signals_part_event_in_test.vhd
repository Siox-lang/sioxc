-- OPEN: 'event and 'last_value of one element of an array signal and of one field of a
-- record signal, read in a process of the testbench. Siox does not build the twin
-- ("no native lowering for this process code yet"). See the .siox file.

entity elementofarray is end;
architecture t of elementofarray is
  type ints is array (0 to 2) of integer;
  signal xs : ints := (1, 2, 3);
begin
  process begin
    wait for 1 ns; xs(0) <= 10;
    wait for 0 fs; report "element event " & boolean'image(xs(0)'event) & " other " & boolean'image(xs(1)'event)
      & " old " & integer'image(xs(0)'last_value);
    wait;
  end process;
end;

entity fieldofrecord is end;
architecture t of fieldofrecord is
  type pair is record a : integer; b : bit; end record;
  signal p : pair := (a => 1, b => '0');
begin
  process begin
    wait for 1 ns; p.a <= 5;
    wait for 0 fs; report "field event " & boolean'image(p.a'event) & " other " & boolean'image(p.b'event)
      & " old " & integer'image(p.a'last_value);
    wait;
  end process;
end;

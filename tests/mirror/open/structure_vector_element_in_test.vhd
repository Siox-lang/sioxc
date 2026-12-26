-- OPEN: the Siox twin does not build (see the .siox). NVC reports:
-- another element: y '0' / written y '0' / w1 y '0' / w2 y '1' / -> ok
entity buf is port (a : in bit; y : out bit := '0'); end;
architecture a of buf is begin y <= a; end;

entity elemin is end;
architecture t of elemin is
  signal v : bit_vector(0 to 3) := "0000"; signal y : bit := '0';
begin
  u : entity work.buf port map (a => v(2), y => y);
  process begin
    wait for 1 ns; v(1) <= '1';
    wait for 0 fs; wait for 0 fs; report "another element: y " & bit'image(y);
    v(2) <= '1'; report "written y " & bit'image(y);
    wait for 0 fs; report "w1 y " & bit'image(y);
    wait for 0 fs; report "w2 y " & bit'image(y);
    wait;
  end process;
end;

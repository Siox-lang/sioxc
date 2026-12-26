-- A design process that writes an array element with an index out of range stops there.
package types_index_write_in_design_p is
  type int4 is array (0 to 3) of integer;
  function img (a : int4) return string;
end package;
package body types_index_write_in_design_p is
  function img (a : int4) return string is begin
    return integer'image(a(0)) & " " & integer'image(a(1)) & " " & integer'image(a(2)) & " " & integer'image(a(3));
  end;
end package body;

use work.types_index_write_in_design_p.all;
entity store is port (clk : in bit; k : in integer; d : in integer; q : out int4 := (0, 0, 0, 0)); end;
architecture a of store is
  signal r : int4 := (0, 0, 0, 0);
begin
  process (clk) begin if clk'event and clk = '1' then r(k) <= d; end if; end process;
  q <= r;
end;

use work.types_index_write_in_design_p.all;
entity place is port (k : in integer; d : in integer; q : out int4 := (0, 0, 0, 0)); end;
architecture a of place is
begin
  process (k, d) begin q <= (0, 0, 0, 0); q(k) <= d; end process;
end;

use work.types_index_write_in_design_p.all;
entity storeoutside is end;
architecture t of storeoutside is
  signal clk : bit := '0'; signal k : integer := 3; signal d : integer := 5; signal q : int4 := (0, 0, 0, 0);
begin
  u : entity work.store port map (clk => clk, k => k, d => d, q => q);
  process begin
    clk <= '1'; wait for 1 ns; report "stored " & img(q);
    clk <= '0'; k <= 4; d <= 6; wait for 1 ns;
    clk <= '1'; wait for 0 fs; report "at the edge";
    wait for 0 fs; report "a delta later " & img(q);
    wait for 1 ns; report "later " & img(q);
    wait;
  end process;
end;

use work.types_index_write_in_design_p.all;
entity placeoutside is end;
architecture t of placeoutside is
  signal k : integer := 3; signal d : integer := 5; signal q : int4 := (0, 0, 0, 0);
begin
  u : entity work.place port map (k => k, d => d, q => q);
  process begin
    wait for 1 ns; report "placed " & img(q);
    k <= 4; wait for 0 fs; report "the index is " & integer'image(k);
    wait for 0 fs; report "a delta later " & img(q);
    wait;
  end process;
end;

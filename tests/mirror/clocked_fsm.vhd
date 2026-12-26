-- State machines with an enumerated state: Moore and Mealy outputs, an output
-- registered at the transition, one process and two, a default arm, a reset
-- state, and what the outputs hold in the delta cycles of a transition.
-- (A state is reported as a number here: Siox prints `Run`, VHDL `run`.)
package fsm is
  type state is (idle, run, done);
  function code (s : state) return integer;
end;
package body fsm is
  function code (s : state) return integer is
  begin
    case s is when idle => return 0; when run => return 1; when done => return 2; end case;
  end;
end;

use work.fsm.all;
entity moore is port (clk : in bit; go : in bit; st : out state := idle; busy : out bit := '0'; done : out bit := '0'); end;
architecture a of moore is
  signal s : state := idle;
begin
  process (clk) begin
    if clk'event and clk = '1' then
      case s is
        when idle => if go = '1' then s <= run; end if;
        when run => s <= work.fsm.done;
        when work.fsm.done => s <= idle;
      end case;
    end if;
  end process;
  st <= s;
  busy <= '1' when s = run else '0';
  done <= '1' when s = work.fsm.done else '0';
end;

use work.fsm.all;
entity mealy is port (clk : in bit; go : in bit; st : out state := idle; ack : out bit := '0'); end;
architecture a of mealy is
  signal s : state := idle;
begin
  process (clk) begin
    if clk'event and clk = '1' then
      case s is
        when idle => if go = '1' then s <= run; end if;
        when run => s <= done;
        when done => s <= idle;
      end case;
    end if;
  end process;
  st <= s;
  ack <= '1' when s = idle and go = '1' else '0';
end;

use work.fsm.all;
entity twoprocess is port (clk : in bit; go : in bit; st : out state := idle; nxt : out state := idle; ack : out bit := '0'); end;
architecture a of twoprocess is
  signal s : state := idle; signal n : state := idle;
begin
  process (clk) begin if clk'event and clk = '1' then s <= n; end if; end process;
  process (s, go) begin
    n <= s; ack <= '0';
    case s is
      when idle => if go = '1' then n <= run; ack <= '1'; end if;
      when run => n <= done;
      when done => n <= idle;
    end case;
  end process;
  st <= s; nxt <= n;
end;

use work.fsm.all;
entity pulse is port (clk : in bit; go : in bit; st : out state := idle; start : out bit := '0'); end;
architecture a of pulse is
  signal s : state := idle; signal p : bit := '0';
begin
  process (clk) begin
    if clk'event and clk = '1' then
      p <= '0';
      case s is
        when idle => if go = '1' then s <= run; p <= '1'; end if;
        when run => s <= done;
        when done => s <= idle;
      end case;
    end if;
  end process;
  st <= s; start <= p;
end;

use work.fsm.all;
entity fallback is port (clk : in bit; st : out state := idle; idle : out bit := '0'); end;
architecture a of fallback is
  signal s : state := done;
begin
  process (clk) begin
    if clk'event and clk = '1' then
      case s is
        when work.fsm.idle => s <= run;
        when others => s <= work.fsm.idle;
      end case;
    end if;
  end process;
  st <= s;
  idle <= '1' when s = work.fsm.idle else '0';
end;

use work.fsm.all;
entity withreset is port (clk : in bit; rst : in bit; go : in bit; st : out state := idle); end;
architecture a of withreset is
  signal s : state := run;
begin
  process (clk, rst) begin
    if rst = '1' then s <= idle;
    elsif clk'event and clk = '1' then
      case s is
        when idle => if go = '1' then s <= run; end if;
        when run => s <= done;
        when done => s <= idle;
      end case;
    end if;
  end process;
  st <= s;
end;

use work.fsm.all;
entity moorewalk is end;
architecture t of moorewalk is
  signal clk : bit := '0'; signal go : bit := '0'; signal st : state := idle;
  signal busy : bit := '0'; signal done : bit := '0';
  impure function img return string is begin return "state " & integer'image(code(st)) & " busy " & bit'image(busy) & " done " & bit'image(done); end;
begin
  u : entity work.moore port map (clk => clk, go => go, st => st, busy => busy, done => done);
  process begin
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "no go: " & img;
    clk <= '0'; go <= '1'; wait for 1 ns; report "go, no edge: " & img;
    clk <= '1';
    wait for 0 fs; report "at the edge: " & img;
    wait for 0 fs; report "one delta later: " & img;
    wait for 0 fs; report "two deltas later: " & img;
    wait for 1 ns; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "next: " & img;
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "next: " & img;
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "go still on: " & img;
    wait;
  end process;
end;

use work.fsm.all;
entity mealyfollows is end;
architecture t of mealyfollows is
  signal clk : bit := '0'; signal go : bit := '0'; signal st : state := idle; signal ack : bit := '0';
begin
  u : entity work.mealy port map (clk => clk, go => go, st => st, ack => ack);
  process begin
    wait for 1 ns; go <= '1';
    wait for 0 fs; report "go seen: ack " & bit'image(ack);
    wait for 0 fs; report "one delta later: ack " & bit'image(ack);
    wait for 1 ns; go <= '0'; wait for 1 ns; report "go off, no edge: state " & integer'image(code(st)) & " ack " & bit'image(ack);
    go <= '1'; wait for 1 ns; clk <= '1';
    wait for 0 fs; report "at the edge: state " & integer'image(code(st)) & " ack " & bit'image(ack);
    wait for 0 fs; report "one delta later: state " & integer'image(code(st)) & " ack " & bit'image(ack);
    wait for 0 fs; report "two deltas later: state " & integer'image(code(st)) & " ack " & bit'image(ack);
    wait for 1 ns; report "settled: state " & integer'image(code(st)) & " ack " & bit'image(ack);
    wait;
  end process;
end;

use work.fsm.all;
entity inputatedge is end;
architecture t of inputatedge is
  signal clk : bit := '0'; signal go : bit := '1'; signal st : state := idle; signal ack : bit := '0';
begin
  u : entity work.mealy port map (clk => clk, go => go, st => st, ack => ack);
  process begin
    wait for 1 ns; report "before: state " & integer'image(code(st)) & " ack " & bit'image(ack);
    go <= '0'; clk <= '1'; wait for 1 ns; report "dropped with the edge: state " & integer'image(code(st)) & " ack " & bit'image(ack);
    clk <= '0'; wait for 1 ns; clk <= '1';
    wait for 0 fs; go <= '1';
    wait for 0 fs; wait for 0 fs; report "raised a delta later: state " & integer'image(code(st)) & " ack " & bit'image(ack);
    wait for 1 ns; report "settled: state " & integer'image(code(st)) & " ack " & bit'image(ack);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "next edge: state " & integer'image(code(st)) & " ack " & bit'image(ack);
    wait;
  end process;
end;

use work.fsm.all;
entity twoprocesses is end;
architecture t of twoprocesses is
  signal clk : bit := '0'; signal go : bit := '0'; signal st : state := idle;
  signal nxt : state := idle; signal ack : bit := '0';
  impure function img return string is begin return "state " & integer'image(code(st)) & " next " & integer'image(code(nxt)) & " ack " & bit'image(ack); end;
begin
  u : entity work.twoprocess port map (clk => clk, go => go, st => st, nxt => nxt, ack => ack);
  process begin
    wait for 1 ns; report "idle: " & img;
    go <= '1';
    wait for 0 fs; wait for 0 fs; report "one delta after go: " & img;
    wait for 0 fs; report "two deltas after go: " & img;
    wait for 1 ns; clk <= '1';
    wait for 0 fs; wait for 0 fs; wait for 0 fs; report "two deltas after the edge: " & img;
    wait for 0 fs; report "three deltas: " & img;
    wait for 0 fs; report "four deltas: " & img;
    wait for 1 ns; clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "next edge: " & img;
    wait;
  end process;
end;

use work.fsm.all;
entity pulseatstart is end;
architecture t of pulseatstart is
  signal clk : bit := '0'; signal go : bit := '1'; signal st : state := idle; signal start : bit := '0';
begin
  u : entity work.pulse port map (clk => clk, go => go, st => st, start => start);
  process begin
    wait for 1 ns; report "before: state " & integer'image(code(st)) & " start " & bit'image(start);
    clk <= '1';
    wait for 0 fs; wait for 0 fs; report "one delta after the edge: state " & integer'image(code(st)) & " start " & bit'image(start);
    wait for 0 fs; report "two deltas after the edge: state " & integer'image(code(st)) & " start " & bit'image(start);
    wait for 1 ns; clk <= '0'; wait for 1 ns; report "clock low: state " & integer'image(code(st)) & " start " & bit'image(start);
    clk <= '1'; wait for 1 ns; report "next edge: state " & integer'image(code(st)) & " start " & bit'image(start);
    wait;
  end process;
end;

use work.fsm.all;
entity defaultarm is end;
architecture t of defaultarm is
  signal clk : bit := '0'; signal st : state := idle; signal idle : bit := '0';
begin
  u : entity work.fallback port map (clk => clk, st => st, idle => idle);
  process begin
    report "at start: state " & integer'image(code(st)) & " idle " & bit'image(idle);
    wait for 0 fs; report "one delta later: state " & integer'image(code(st)) & " idle " & bit'image(idle);
    wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 1: state " & integer'image(code(st)) & " idle " & bit'image(idle);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 2: state " & integer'image(code(st)) & " idle " & bit'image(idle);
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge 3: state " & integer'image(code(st)) & " idle " & bit'image(idle);
    wait;
  end process;
end;

use work.fsm.all;
entity resetstate is end;
architecture t of resetstate is
  signal clk : bit := '0'; signal rst : bit := '0'; signal go : bit := '1'; signal st : state := idle;
begin
  u : entity work.withreset port map (clk => clk, rst => rst, go => go, st => st);
  process begin
    wait for 1 ns; report "declared: state " & integer'image(code(st));
    clk <= '1'; wait for 1 ns; report "edge 1: state " & integer'image(code(st));
    rst <= '1'; wait for 0 fs; wait for 0 fs; report "one delta after reset: state " & integer'image(code(st));
    wait for 0 fs; report "two deltas after reset: state " & integer'image(code(st));
    clk <= '0'; wait for 1 ns; clk <= '1'; wait for 1 ns; report "edge under reset: state " & integer'image(code(st));
    clk <= '0'; rst <= '0'; wait for 1 ns; report "released: state " & integer'image(code(st));
    clk <= '1'; wait for 1 ns; report "edge 3: state " & integer'image(code(st));
    wait;
  end process;
end;

// The same block in Verilog, beside the Siox one.
module twin(input clk, d, e, enable, output reg q, slow_q, output [7:0] both, sum);
  reg slow = 0; reg [7:0] seen = 0, total = 0; reg d_was = 0, e_was = 0;
  always @(posedge clk) if (enable) begin q <= d; slow <= ~slow; total <= total + 1; end
  always @(posedge slow) slow_q <= d ^ e;
  always @(d or e) begin
    if (d !== d_was && e !== e_was) seen <= seen + 1;
    d_was = d; e_was = e;
  end
  assign both = seen;
  assign sum = total + seen;
endmodule

module register(input clk, d, output reg q);
  always @(posedge clk) q <= d;
endmodule

module tb;
  reg clk = 0, enable = 1, d = 0, e = 0;
  // A ring through both: a register of Verilog feeds the block and one of the
  // block feeds the next of Verilog, all on one clock.
  reg [3:0] ring = 4'b0110, ring_t = 4'b0110;
  wire q, slow_q, q_t, slow_q_t; wire [7:0] both, sum, both_t, sum_t;
  // Verilog registers of the block's output, before and after it in the order
  // of the source: neither may see what the same edge changes.
  wire held_1, held_2, held_t;
  register one(clk, q, held_1);
  Together dut(clk, ring[3], e, enable, q, slow_q, both, sum);
  register two(clk, q, held_2);
  register three(clk, q_t, held_t);
  twin tw(clk, ring_t[3], e, enable, q_t, slow_q_t, both_t, sum_t);
  always @(posedge clk) begin
    ring <= {ring[2:0], q === 1'bx ? 1'b1 : ~q};
    ring_t <= {ring_t[2:0], q_t === 1'bx ? 1'b1 : ~q_t};
    if (ring[1]) e <= ~e;
  end
  integer i;
  initial begin
    for (i = 0; i < 200; i = i + 1) begin
      #1 clk = 1;
      if (i % 50 == 49) enable = ~enable;
      #1 clk = 0;
      if (q !== q_t || slow_q !== slow_q_t || ring !== ring_t || both !== both_t ||
          held_1 !== held_t || held_2 !== held_t || sum !== sum_t) begin
        $display("%0d: q %b%b slow_q %b%b ring %b %b both %d %d sum %d %d", i, q, q_t, slow_q,
          slow_q_t, ring, ring_t, both, both_t, sum, sum_t);
        $finish(1);
      end
    end
    $display("both %0d sum %0d ring %b", both, sum, ring);
    $finish;
  end
endmodule

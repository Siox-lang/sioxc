`timescale 1fs/1fs
module Stage(input clk, input [7:0] d, output [7:0] q);
  reg [7:0] held = 0;
  always @(posedge clk) held <= d;
  assign q = held;
endmodule

module Probe(input clk, input [7:0] d, input signed [69:0] wide, input [0:3] up,
  output [7:0] q, output signed [69:0] wide_next);
  wire [7:0] first;
  Stage u0(clk, d, first);
  Stage u1(clk, first, q);
  assign wide_next = wide + 1;
endmodule

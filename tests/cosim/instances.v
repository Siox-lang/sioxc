module twin(input clk, input [7:0] d, output reg [7:0] q);
  always @(posedge clk) q <= d;
endmodule

module tb;
  parameter stages = 20;
  reg clk = 0; reg [7:0] first = 0; integer step;
  wire [8 * stages + 7:0] line, twins; wire [stages:1] differ;
  assign line[7:0] = first; assign twins[7:0] = first;
  genvar i;
  generate for (i = 1; i <= stages; i = i + 1) begin : chain
    wire signed [63:0] changed;
    Stage dut(clk, line[8 * i - 1 -: 8], line[8 * i + 7 -: 8], changed);
    twin other(clk, twins[8 * i - 1 -: 8], twins[8 * i + 7 -: 8]);
    assign differ[i] = line[8 * i + 7 -: 8] !== twins[8 * i + 7 -: 8];
  end endgenerate
  initial begin
    for (step = 1; step <= 60; step = step + 1) begin
      first = step * 37; #1 clk = 1; #1 clk = 0; #1;
      if (differ) begin $display("step %0d: %b", step, differ); $finish(1); end
    end
    $display("stages end with %0d and %0d", line[15:8], line[8 * stages + 7 -: 8]);
    $finish;
  end
endmodule

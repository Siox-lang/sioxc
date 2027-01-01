module tb;
  reg clk = 0, go = 0; reg [1:0] to_block; reg [3:0] level_in; reg signed [3:0] step_in;
  wire [1:0] from_block, now_in; wire [3:0] level_out; wire signed [3:0] step_out;
  Enums dut(.clk(clk), .state(to_block), .request_go(go), .request_level(level_in), .step(step_in),
    .state_o(from_block), .level_o(level_out), .now(now_in), .step_o(step_out));
  task same(input integer state, input integer level, input integer step);
    begin
      to_block = state; level_in = level; step_in = step;
      #1 if (from_block !== to_block || level_out !== level_in || step_out !== step_in) begin
        $display("%b %b, %b %b, %b %b", to_block, from_block, level_in, level_out, step_in, step_out);
        $finish(1);
      end
    end
  endtask
  task tick(input integer state);
    begin
      #1 clk = 1; #1 clk = 0;
      if (now_in !== state) begin $display("now %b", now_in); $finish(1); end
    end
  endtask
  initial begin
    // An unknown value is the one that an unset value of the type is.
    #1 if (from_block !== dut.State_Idle || level_out !== 2 || step_out !== 1) begin
      $display("unknown: %b %b", from_block, level_out); $finish(1);
    end
    same(dut.State_Run, dut.Level_High, dut.Step_Down); same(2, 9, 1); same(0, 6, -5); same(1, 5, 1);
    tick(0); go = 1; tick(1); tick(2); tick(0);
    $display("all values the same");
    $finish;
  end
endmodule

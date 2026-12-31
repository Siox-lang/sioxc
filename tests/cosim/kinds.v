module tb;
  reg a, b, t, bus_valid; reg [8:0] c; reg [4:0] d; reg [7:0] u; reg signed [69:0] s;
  reg signed [63:0] i; reg signed [63:0] r = 0; real x = 0; reg [3:0] bus_data; reg [0:3] up; reg [0:0] one;
  wire a_o, b_o, t_o, signal_valid; wire [8:0] c_o; wire [4:0] d_o; wire [7:0] u_o;
  wire signed [69:0] s_o; wire signed [63:0] i_o, r_o; wire real x_o; wire [3:0] signal_data;
  wire [0:3] up_o; wire [0:0] one_o;
  Kinds dut(.a(a), .b(b), .c(c), .d(d), .u(u), .s(s), .i(i), .r(r), .t(t), .x(x),
    .bus_valid(bus_valid), .bus_data(bus_data), .up(up), .one(one),
    .a_o(a_o), .b_o(b_o), .c_o(c_o), .d_o(d_o), .u_o(u_o), .s_o(s_o), .i_o(i_o), .r_o(r_o),
    .t_o(t_o), .x_o(x_o), .signal_valid(signal_valid), .signal_data(signal_data), .up_o(up_o),
    .one_o(one_o));
  task check;
    begin
      #1 if (a_o !== a || b_o !== b || c_o !== c || d_o !== d || u_o !== u || s_o !== s ||
             i_o !== i || r_o !== r || t_o !== t || x_o != x || signal_valid !== bus_valid ||
             signal_data !== bus_data || up_o !== up || one_o !== one) begin
        $display("%b%b %b%b %b %b %b %b %b %b %d %d %d %d %d %d %b%b %g %g", a, a_o, b, b_o, c,
          c_o, d, d_o, u, u_o, s, s_o, i, i_o, r, r_o, t, t_o, x, x_o);
        $finish(1);
      end
    end
  endtask
  initial begin
    // Without an unknown value of its own, a type takes 0 for one.
    #1 if (a_o !== 1'bx || u_o !== 8'bx || b_o !== 0 || i_o !== 0 || t_o !== 0) begin
      $display("unknown: %b %b %b %d %b", a_o, u_o, b_o, i_o, t_o); $finish(1);
    end
    a = 1; b = 1; c = 9'b01xz01xz1; d = 5'b10110; u = 8'b1010x01z; s = -5; r = 9; t = 1;
    i = 64'h8000000000000000; x = -2.5e-300; bus_valid = 1'bz; bus_data = 4'b01zx; up = 4'b0010;
    one = 1; check;
    s = {2'b01, {68{1'b1}}}; i = 64'h7fffffffffffffff; r = 0; t = 0; x = 1.0 / 3.0; b = 0;
    d = 1; u = 8'h80; c = 9'h100; up = 4'b1000; one = 1'bx; a = 0; bus_valid = 0; check;
    $display("all kinds the same");
    $finish;
  end
endmodule

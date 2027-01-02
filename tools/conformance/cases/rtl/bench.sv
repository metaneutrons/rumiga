// One clock per asserted clk7_en. Only the inputs cross into the simulator.
`default_nettype none
module bench;
    reg clk = 0, reset, wr, count, exter, serial, flag;
    reg [3:0] rs;
    reg [7:0] data, address, last_read, hi, mid, lo;
    reg [15:0] cmd, ena, req;
    wire [7:0] tod_out, icr;
    wire [15:0] custom_out;
    wire alarm, irq;
    wire [2:0] ipl_n;
    wire [2:0] level = ~ipl_n;

    cia_timerd tod(
        .clk(clk), .clk7_en(1'b1), .reset(reset), .wr(wr),
        .tlo(rs == 8), .tme(rs == 9), .thi(rs == 10), .tcr(rs == 15),
        .data_in(data), .data_out(tod_out), .count(count), .irq(alarm)
    );
    cia_int cia(
        .clk(clk), .clk7_en(1'b1), .reset(reset), .wr(wr), .icrs(rs == 13),
        .ta(1'b0), .tb(1'b0), .alrm(alarm), .flag(flag), .ser(serial),
        .data_in(data), .data_out(icr), .irq(irq)
    );
    paula_intcontroller paula(
        .clk(clk), .clk7_en(1'b1), .reset(reset), .reg_address_in(address),
        .data_in(cmd), .data_out(custom_out),
        .int2(irq && !exter), .int6(irq && exter), .int3(1'b0),
        .rxint(1'b0), .txint(1'b0), .vblint(1'b0), .blckint(1'b0),
        .syncint(1'b0), .audint(4'b0), .audpen(), .rbfmirror(), ._ipl(ipl_n)
    );

    task cycle;
        begin
            #1; clk = 1; #1; clk = 0; #1;
        end
    endtask

    integer fd, n, tick, route, source, write_en, sel, val, custom, word_in;
    initial begin
        fd = $fopen("vectors.txt", "r");
        if (!fd) $fatal(1, "Missing vectors.txt");
        while (!$feof(fd)) begin
            n = $fscanf(fd, "%d %d %d %d %d %d %d %d\n",
                        tick, route, source, write_en, sel, val, custom, word_in);
            if (n != 8) $fatal(1, "Malformed input");
            exter = route[0];
            if (tick == 4) begin
                serial = 0; flag = 0;
                reset = 1; rs = 0; wr = 0; count = 0; data = 0;
                address = 0; cmd = 0; last_read = 0;
                repeat (3) cycle();
                reset = 0;
            end
            count = source == 1; serial = source == 2; flag = source == 3;
            wr = write_en[0]; rs = sel[3:0]; data = val[7:0];
            address = custom[8:1]; cmd = word_in[15:0];
            // Capture the data before a destructive bus read.
            #1;
            if (!wr && rs != 0) last_read = tod_out | icr;
            cycle();
            // Combinational peeks only. No strobes or clocks during observation.
            wr = 0; count = 0;
            rs = 8; address = 8'h0e; #1; lo = tod_out; ena = custom_out;
            rs = 9; address = 8'h0f; #1; mid = tod_out; req = custom_out;
            rs = 10; #1; hi = tod_out;
            rs = 13; #1;
            $display("%0d %02h %02h%02h%02h %02h %01h %04h %04h %01h",
                     tick, last_read, hi, mid, lo, icr, irq, ena, req, level);
        end
        $fclose(fd);
    end
endmodule

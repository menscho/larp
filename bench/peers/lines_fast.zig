const std = @import("std");

var data: [524288]u8 = undefined;

pub fn main(init: std.process.Init) !void {
    var in = std.Io.File.stdin().reader(init.io, &.{});
    var total: u64 = 0;
    while (true) {
        const n = try in.interface.readSliceShort(&data);
        total += std.mem.countScalar(u8, data[0..n], '\n');
        if (n < data.len) break;
    }
    var buf: [64]u8 = undefined;
    var out = std.Io.File.stdout().writer(init.io, &buf);
    try out.interface.print("{d}\n", .{total});
    try out.interface.flush();
}

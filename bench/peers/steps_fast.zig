const std = @import("std");

fn steps(start: u64) u64 {
    var n: u64 = @ctz(start);
    var x = start >> @intCast(n);
    while (x > 1) {
        const y = 3 *% x +% 1;
        const k = @ctz(y);
        x = y >> @intCast(k);
        n += 1 + @as(u64, k);
    }
    return n;
}

pub fn main(init: std.process.Init) !void {
    var total: u64 = 0;
    for (1..1000001) |i| total += steps(i);
    var buf: [64]u8 = undefined;
    var out = std.Io.File.stdout().writer(init.io, &buf);
    try out.interface.print("{d}\n", .{total});
    try out.interface.flush();
}

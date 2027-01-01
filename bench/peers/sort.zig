const std = @import("std");

var v: [4194304]u32 = undefined;

pub fn main(init: std.process.Init) !void {
    var x: u64 = 88172645463325252;
    for (&v) |*e| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        e.* = @intCast(x >> 32);
    }
    std.mem.sortUnstable(u32, &v, {}, std.sort.asc(u32));
    var sum: u64 = 0;
    for (&v, 1..) |e, i| sum +%= i * e;
    var buf: [64]u8 = undefined;
    var out = std.Io.File.stdout().writer(init.io, &buf);
    try out.interface.print("{d}\n", .{sum});
    try out.interface.flush();
}

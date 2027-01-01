const std = @import("std");

const limit = 16777216;
var odd: [limit / 128]u64 = @splat(0);

pub fn main(init: std.process.Init) !void {
    odd[0] = 1;
    var p: u64 = 3;
    while (p * p < limit) : (p += 2) {
        const i = p / 2;
        if (odd[i >> 6] >> @truncate(i) & 1 != 0) continue;
        var j = p * p / 2;
        if (p <= 32) {
            const base = std.mem.alignForward(u64, j, 64);
            while (j < base) : (j += p) odd[j >> 6] |= @as(u64, 1) << @truncate(j);
            var mask: u64 = 0;
            while (j < base + 64) : (j += p) mask |= @as(u64, 1) << @intCast(j - base);
            const phase: u6 = @intCast(64 % p);
            const back: u6 = @intCast(p - phase);
            for (odd[base >> 6 ..]) |*word| {
                word.* |= mask;
                mask = mask >> phase | mask << back;
            }
        } else {
            while (j < limit / 2) : (j += p) odd[j >> 6] |= @as(u64, 1) << @truncate(j);
        }
    }
    var crossed: u64 = 0;
    for (&odd) |w| crossed += @popCount(w);
    var buf: [64]u8 = undefined;
    var out = std.Io.File.stdout().writer(init.io, &buf);
    try out.interface.print("{d}\n", .{1 + limit / 2 - crossed});
    try out.interface.flush();
}

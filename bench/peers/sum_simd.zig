//! Separators of 64 bytes at once, then eight digits per multiplication.
const std = @import("std");

var data: [65536]u8 = undefined;

fn decimal8(x: u64) u64 {
    var v = x & 0x0f0f0f0f0f0f0f0f;
    v = (v * 10 + (v >> 8)) & 0x00ff00ff00ff00ff;
    v = (v * 100 + (v >> 16)) & 0x0000ffff0000ffff;
    return (v & 0xffffffff) * 10000 + (v >> 32);
}

fn slow(bytes: []const u8, start: u64) u64 {
    var value = start;
    for (bytes) |c| value = value *% 10 +% (c - '0');
    return value;
}

fn token(start: usize, end: usize, value: u64) !u64 {
    switch (data[end]) {
        ' ', '\t', '\r', '\n' => {},
        else => return error.Malformed,
    }
    const n = end - start;
    if (n == 0) return value;
    if (value != 0 or n > 16 or end < 16) return slow(data[start..end], value);
    const low = std.mem.readInt(u64, data[end - 8 ..][0..8], .little);
    if (n <= 8) return decimal8(low & @as(u64, std.math.maxInt(u64)) << @intCast((8 - n) * 8));
    const high = std.mem.readInt(u64, data[end - 16 ..][0..8], .little);
    return decimal8(high & @as(u64, std.math.maxInt(u64)) << @intCast((16 - n) * 8)) * 100000000 + decimal8(low);
}

pub fn main(init: std.process.Init) !void {
    var in = std.Io.File.stdin().reader(init.io, &.{});
    var value: u64 = 0;
    var total: u64 = 0;
    while (true) {
        const n = try in.interface.readSliceShort(&data);
        var start: usize = 0;
        var base: usize = 0;
        while (base + 64 <= n) : (base += 64) {
            const v: @Vector(64, u8) = data[base..][0..64].*;
            var ends: u64 = @bitCast(v -% @as(@Vector(64, u8), @splat('0')) > @as(@Vector(64, u8), @splat(9)));
            while (ends != 0) : (ends &= ends - 1) {
                const end = base + @ctz(ends);
                total +%= try token(start, end, value);
                value = 0;
                start = end + 1;
            }
        }
        for (base..n) |end| {
            if (data[end] -% '0' <= 9) continue;
            total +%= try token(start, end, value);
            value = 0;
            start = end + 1;
        }
        value = slow(data[start..n], value);
        if (n < data.len) break;
    }
    var buf: [64]u8 = undefined;
    var out = std.Io.File.stdout().writer(init.io, &buf);
    try out.interface.print("{d}\n", .{total +% value});
    try out.interface.flush();
}

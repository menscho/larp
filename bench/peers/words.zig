const std = @import("std");

pub fn main(init: std.process.Init) !void {
    const gpa = init.arena.allocator();
    var in = std.Io.File.stdin().reader(init.io, &.{});
    const text = try in.interface.allocRemaining(gpa, .unlimited);
    var counts: std.StringHashMapUnmanaged(u64) = .empty;
    var top: u64 = 0;
    var words = std.mem.tokenizeAny(u8, text, " \t\r\n");
    while (words.next()) |word| {
        const slot = try counts.getOrPut(gpa, word);
        if (!slot.found_existing) slot.value_ptr.* = 0;
        slot.value_ptr.* += 1;
        top = @max(top, slot.value_ptr.*);
    }
    var buf: [64]u8 = undefined;
    var out = std.Io.File.stdout().writer(init.io, &buf);
    try out.interface.print("{d} {d}\n", .{ counts.count(), top });
    try out.interface.flush();
}

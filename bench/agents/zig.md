# Zig 0.17.1 input and output

```zig
const std = @import("std");

pub fn main(init: std.process.Init) !void {
    const gpa = init.arena.allocator();
    var in = std.Io.File.stdin().reader(init.io, &.{});
    const text = try in.interface.allocRemaining(gpa, .unlimited);
    var buf: [4096]u8 = undefined;
    var out = std.Io.File.stdout().writer(init.io, &buf);
    var counts: std.StringArrayHashMapUnmanaged(u64) = .empty; // keeps insertion order
    var list: std.ArrayList(i64) = .empty; // the allocator is an argument of each call
    var words = std.mem.tokenizeAny(u8, text, " \t\r\n");
    while (words.next()) |word| {
        const slot = try counts.getOrPut(gpa, word);
        if (!slot.found_existing) slot.value_ptr.* = 0;
        slot.value_ptr.* += 1;
        try list.append(gpa, std.fmt.parseInt(i64, word, 10) catch continue);
    }
    std.mem.sort(i64, list.items, {}, std.sort.asc(i64));
    for (counts.keys(), counts.values()) |k, v| try out.interface.print("{s} {d}\n", .{ k, v });
    try out.interface.writeAll("done\n");
    try out.interface.flush();
}
```

`std.process.exit(1)` ends the program with a status. An error returned from `main` exits with 1. Unused locals and never mutated `var` are compile errors. Integer overflow panics in safe builds, `+%` wraps, `std.math.add` returns an error.

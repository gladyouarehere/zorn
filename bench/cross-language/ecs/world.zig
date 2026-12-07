const std = @import("std");

extern "c" fn printf(format: [*:0]const u8, ...) c_int;
extern "c" fn strtoul(value: [*:0]const u8, end: ?*[*:0]u8, base: c_int) c_ulong;

const width = 256;
const lanes = 4 * width;
const nil = std.math.maxInt(u32);
const Handle = struct { index: u32 = 0, generation: u32 = 0 };
const Lane = struct { current: Handle = .{}, retired: Handle = .{} };
const Entity = struct {
    id: u32,
    x: u32,
    y: u32,
    velocity: u32,

    fn spawn(id: u32) Entity {
        return .{ .id = id, .x = id * 3, .y = id * 5, .velocity = 1 + id % 31 };
    }
};

const Arena = struct {
    slots: []Entity,
    generations: []u32,
    high: u32 = 0,
    free_head: u32 = nil,

    fn live(a: *const Arena, h: Handle) bool {
        return h.index < a.high and h.generation & 1 != 0 and a.generations[h.index] == h.generation;
    }

    fn at(a: *Arena, h: Handle) *Entity {
        if (!a.live(h)) @panic("stale handle");
        return &a.slots[h.index];
    }

    fn release(a: *Arena, h: Handle) bool {
        if (!a.live(h)) return false;
        a.generations[h.index] += 1;
        if (a.generations[h.index] != nil - 1) {
            a.slots[h.index].id = a.free_head;
            a.free_head = h.index;
        }
        return true;
    }

    fn allocate(a: *Arena, e: Entity) Handle {
        var i = a.free_head;
        if (i == nil) {
            i = a.high;
            a.high += 1;
        } else {
            a.free_head = a.slots[i].id;
        }
        a.slots[i] = e;
        a.generations[i] += 1;
        return .{ .index = i, .generation = a.generations[i] };
    }
};

fn mix(hash: u64, value: u64) u64 {
    return (hash ^ value) *% 1099511628211;
}

const World = struct {
    size: u32,
    arena: Arena,
    events: [lanes]Lane = @splat(.{}),
    tick: u32 = 0,
    accepted: u64 = 0,
    rejected: u64 = 0,

    fn populate(w: *World) void {
        const stride = w.size / lanes;
        for (0..w.size) |index| {
            const h = w.arena.allocate(Entity.spawn(@intCast(index)));
            if (index < stride * lanes and index % stride == 0) w.events[index / stride].current = h;
        }
    }

    fn step(w: *World) void {
        const bucket = w.tick % 4 * width;
        if (w.tick != 0) {
            const previous = (bucket + 3 * width) % lanes;
            for (w.events[previous .. previous + width]) |event| {
                w.arena.at(event.current).velocity += 7;
                w.accepted += 1;
            }
        }
        const due = w.events[bucket .. bucket + width];
        for (due) |event| {
            if (event.retired.generation != 0) {
                if (w.arena.release(event.retired)) @panic("stale release succeeded");
                w.rejected += 1;
            }
        }
        for (due) |*event| {
            if (!w.arena.release(event.current)) @panic("live release failed");
            event.retired = event.current;
        }
        for (due, 0..) |*event, index| {
            const id = w.size + w.tick * width + @as(u32, @intCast(index));
            event.current = w.arena.allocate(Entity.spawn(id));
        }
        for (0..w.arena.high) |index| {
            const gen = w.arena.generations[index];
            if (gen & 1 != 0) {
                const e = w.arena.at(.{ .index = @intCast(index), .generation = gen });
                e.x +%= e.velocity;
                e.y +%= e.x;
            }
        }
        w.tick += 1;
    }

    fn checksum(w: *World) u64 {
        var hash = mix(mix(mix(14695981039346656037, w.tick), w.accepted), w.rejected);
        var count: u32 = 0;
        for (0..w.arena.high) |index| {
            const gen = w.arena.generations[index];
            if (gen & 1 != 0) {
                const e = w.arena.at(.{ .index = @intCast(index), .generation = gen });
                for ([_]u32{ e.id, e.x, e.y, e.velocity }) |word| hash = mix(hash, word);
                count += 1;
            }
        }
        if (count != w.size) @panic("incorrect live count");
        for (w.events) |event| hash = mix(hash, w.arena.at(event.current).id);
        return hash;
    }
};

fn nowNs() u64 {
    var time: std.c.timespec = undefined;
    if (std.c.clock_gettime(.MONOTONIC, &time) != 0) @panic("clock_gettime failed");
    return @as(u64, @intCast(time.sec)) * 1000000000 + @as(u64, @intCast(time.nsec));
}

pub export fn main(argc: c_int, argv: [*]const [*:0]const u8) c_int {
    if (argc != 4) return 2;
    const size: u32 = @intCast(strtoul(argv[1], null, 10));
    const warmup = strtoul(argv[2], null, 10);
    const ticks = strtoul(argv[3], null, 10);
    const allocator = std.heap.c_allocator;
    const slots = allocator.alloc(Entity, size) catch @panic("allocating entities");
    defer allocator.free(slots);
    const generations = allocator.alloc(u32, size) catch @panic("allocating generations");
    defer allocator.free(generations);
    @memset(generations, 0);
    const frames = allocator.alloc(u64, ticks) catch @panic("allocating frame times");
    defer allocator.free(frames);
    var world: World = .{ .size = size, .arena = .{ .slots = slots, .generations = generations } };
    world.populate();
    for (0..warmup) |_| world.step();
    for (frames) |*frame| {
        const start = nowNs();
        world.step();
        frame.* = nowNs() - start;
    }
    _ = printf("%016llx\n", @as(c_ulonglong, world.checksum()));
    for (frames) |frame| _ = printf("%llu\n", @as(c_ulonglong, frame));
    return 0;
}

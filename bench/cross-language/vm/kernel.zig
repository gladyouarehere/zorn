const std = @import("std");
const Instruction = extern struct { op: i64, arg: i64 };
const Node = extern struct { op: i64, value: i64 };
const ResultState = extern struct { registers: [8]i64, memory: [128]i64, steps: u64 };

fn pop(stack: *[1024]i64, sp: *usize) i64 {
    std.debug.assert(sp.* > 0);
    sp.* -= 1;
    return stack[sp.*];
}
fn push(stack: *[1024]i64, sp: *usize, value: i64) void {
    stack[sp.*] = value;
    sp.* += 1;
}
fn idx(value: i64) usize { return @intCast(value); }

pub export fn vm_run(code: [*]const Instruction, length: usize, output: *ResultState) void {
    var stack: [1024]i64 = @splat(0);
    var locals: [512]i64 = @splat(0);
    var memory: [128]i64 = @splat(0);
    var returns: [64]usize = @splat(0);
    var sp: usize = 0;
    var depth: usize = 0;
    var pc: usize = 0;
    var steps: u64 = 0;
    while (true) {
        std.debug.assert(pc < length);
        const ins = code[pc]; pc += 1; steps += 1;
        std.debug.assert(steps <= 10_000_000);
        switch (ins.op) {
            0 => break,
            1 => push(&stack, &sp, ins.arg),
            2 => { _ = pop(&stack, &sp); },
            3 => { std.debug.assert(sp > 0); push(&stack, &sp, stack[sp - 1]); },
            4 => { const y = pop(&stack, &sp); const x = pop(&stack, &sp); push(&stack, &sp, y); push(&stack, &sp, x); },
            5...15, 25...29 => {
                const y = pop(&stack, &sp); const x = pop(&stack, &sp);
                const result: i64 = switch (ins.op) {
                    5 => x + y, 6 => x - y, 7 => x * y, 8 => @divTrunc(x, y), 9 => @rem(x, y),
                    10 => @intFromBool(x == y), 11 => @intFromBool(x != y),
                    12 => @intFromBool(x < y), 13 => @intFromBool(x <= y),
                    14 => @intFromBool(x > y), 15 => @intFromBool(x >= y),
                    25 => x & y, 26 => x | y, 27 => x ^ y,
                    28 => x << @as(u6, @intCast(y)), 29 => x >> @as(u6, @intCast(y)),
                    else => unreachable,
                };
                push(&stack, &sp, result);
            },
            16 => pc = idx(ins.arg),
            17 => { if (pop(&stack, &sp) == 0) pc = idx(ins.arg); },
            18 => { if (pop(&stack, &sp) != 0) pc = idx(ins.arg); },
            19 => { const i = idx(ins.arg); std.debug.assert(i < 8); push(&stack, &sp, locals[depth * 8 + i]); },
            20 => { const i = idx(ins.arg); std.debug.assert(i < 8); locals[depth * 8 + i] = pop(&stack, &sp); },
            21 => {
                const x = pop(&stack, &sp); returns[depth] = pc; depth += 1;
                std.debug.assert(depth < 64); @memset(locals[depth * 8 ..][0..8], 0);
                locals[depth * 8] = x; pc = idx(ins.arg);
            },
            22 => { std.debug.assert(depth > 0); depth -= 1; pc = returns[depth]; },
            23 => { const i = idx(pop(&stack, &sp)); push(&stack, &sp, memory[i]); },
            24 => { const x = pop(&stack, &sp); const i = idx(pop(&stack, &sp)); memory[i] = x; },
            30 => { const x = pop(&stack, &sp); push(&stack, &sp, -x); },
            31 => {},
            else => unreachable,
        }
    }
    std.debug.assert(sp == 0 and depth == 0);
    @memcpy(&output.registers, locals[0..8]);
    output.memory = memory;
    output.steps = steps;
}

pub export fn ast_run(tree: [*]const Node, index: usize, visits: *u64) i64 {
    visits.* += 1;
    const node = tree[index];
    if (node.op == 0) return node.value;
    const x = ast_run(tree, 2 * index + 1, visits);
    const y = ast_run(tree, 2 * index + 2, visits);
    return switch (node.op) { 1 => x + y, 2 => x - y, 3 => x * y, else => unreachable };
}

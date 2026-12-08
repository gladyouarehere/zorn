#include "kernel.h"
#include <assert.h>
#include <string.h>

/* The supplied guests stay within i64 range and use valid indexes and shifts.
 * Their result and complete memory are validated after every invocation. */
void vm_run(const instruction_t *code, size_t length, result_t *result) {
    int64_t stack[1024] = {0}, locals[512] = {0}, memory[128] = {0};
    size_t returns[64] = {0}, sp = 0, depth = 0, pc = 0;
    uint64_t steps = 0;
    int64_t x, y;
#define POP() (assert(sp > 0), stack[--sp])
#define PUSH(v) do { assert(sp < 1024); stack[sp++] = (v); } while (0)
    for (;;) {
        assert(pc < length && ++steps <= 10000000);
        instruction_t ins = code[pc++];
        switch (ins.op) {
        case 0: goto done;
        case 1: PUSH(ins.arg); break;
        case 2: (void)POP(); break;
        case 3: assert(sp > 0); x = stack[sp - 1]; PUSH(x); break;
        case 4: y = POP(); x = POP(); PUSH(y); PUSH(x); break;
        case 5: y = POP(); x = POP(); PUSH(x + y); break;
        case 6: y = POP(); x = POP(); PUSH(x - y); break;
        case 7: y = POP(); x = POP(); PUSH(x * y); break;
        case 8: y = POP(); x = POP(); assert(y != 0); PUSH(x / y); break;
        case 9: y = POP(); x = POP(); assert(y != 0); PUSH(x % y); break;
        case 10: y = POP(); x = POP(); PUSH(x == y); break;
        case 11: y = POP(); x = POP(); PUSH(x != y); break;
        case 12: y = POP(); x = POP(); PUSH(x < y); break;
        case 13: y = POP(); x = POP(); PUSH(x <= y); break;
        case 14: y = POP(); x = POP(); PUSH(x > y); break;
        case 15: y = POP(); x = POP(); PUSH(x >= y); break;
        case 16: assert(ins.arg >= 0); pc = (size_t)ins.arg; break;
        case 17: x = POP(); if (!x) { assert(ins.arg >= 0); pc = (size_t)ins.arg; } break;
        case 18: x = POP(); if (x) { assert(ins.arg >= 0); pc = (size_t)ins.arg; } break;
        case 19: assert(ins.arg >= 0 && ins.arg < 8); PUSH(locals[depth * 8 + (size_t)ins.arg]); break;
        case 20: assert(ins.arg >= 0 && ins.arg < 8); locals[depth * 8 + (size_t)ins.arg] = POP(); break;
        case 21:
            x = POP(); assert(depth < 63 && ins.arg >= 0); returns[depth++] = pc;
            memset(locals + depth * 8, 0, 8 * sizeof *locals);
            locals[depth * 8] = x; pc = (size_t)ins.arg; break;
        case 22: assert(depth > 0); pc = returns[--depth]; break;
        case 23: x = POP(); assert(x >= 0 && x < 128); PUSH(memory[x]); break;
        case 24: y = POP(); x = POP(); assert(x >= 0 && x < 128); memory[x] = y; break;
        case 25: y = POP(); x = POP(); PUSH(x & y); break;
        case 26: y = POP(); x = POP(); PUSH(x | y); break;
        case 27: y = POP(); x = POP(); PUSH(x ^ y); break;
        case 28: y = POP(); x = POP(); assert(x >= 0 && y >= 0 && y < 63); PUSH(x << y); break;
        case 29: y = POP(); x = POP(); assert(x >= 0 && y >= 0 && y < 63); PUSH(x >> y); break;
        case 30: x = POP(); PUSH(-x); break;
        case 31: break;
        default: assert(0);
        }
    }
done:
    assert(sp == 0 && depth == 0);
    memcpy(result->registers, locals, sizeof result->registers);
    memcpy(result->memory, memory, sizeof result->memory);
    result->steps = steps;
#undef PUSH
#undef POP
}

int64_t ast_run(const node_t *tree, size_t index, uint64_t *visits) {
    (*visits)++;
    node_t node = tree[index];
    if (!node.op) return node.value;
    int64_t a = ast_run(tree, 2 * index + 1, visits);
    int64_t b = ast_run(tree, 2 * index + 2, visits);
    if (node.op == 1) return a + b;
    if (node.op == 2) return a - b;
    return a * b;
}

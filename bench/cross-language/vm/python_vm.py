#!/usr/bin/env python3
"""Python VM and recursive expression evaluator used in the comparison."""
import json
from pathlib import Path
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from vm.programs import CODE, FRAMES, LOCALS, MEMORY, STACK


def run_vm(code, coverage=None):
    stack = [0] * STACK
    memory = [0] * MEMORY
    locals_ = [0] * (FRAMES * LOCALS)
    returns = [0] * FRAMES
    sp = pc = depth = steps = 0
    while True:
        op, arg = code[pc]
        if coverage is not None:
            coverage.add(op)
        pc += 1
        steps += 1
        if steps > 10_000_000:
            raise ValueError("guest instruction limit exceeded")
        if op == 0:
            break
        elif op == 1:
            stack[sp] = arg; sp += 1
        elif op == 2:
            sp -= 1
        elif op == 3:
            stack[sp] = stack[sp - 1]; sp += 1
        elif op == 4:
            stack[sp - 1], stack[sp - 2] = stack[sp - 2], stack[sp - 1]
        elif 5 <= op <= 15 or 25 <= op <= 29:
            sp -= 1
            x, y = stack[sp - 1], stack[sp]
            if op == 5: value = x + y
            elif op == 6: value = x - y
            elif op == 7: value = x * y
            elif op == 8: value = abs(x) // abs(y) * (-1 if (x < 0) != (y < 0) else 1)
            elif op == 9: value = x - abs(x) // abs(y) * (-1 if (x < 0) != (y < 0) else 1) * y
            elif op == 10: value = int(x == y)
            elif op == 11: value = int(x != y)
            elif op == 12: value = int(x < y)
            elif op == 13: value = int(x <= y)
            elif op == 14: value = int(x > y)
            elif op == 15: value = int(x >= y)
            elif op == 25: value = x & y
            elif op == 26: value = x | y
            elif op == 27: value = x ^ y
            elif op == 28: value = x << y
            else: value = x >> y
            if not -(1 << 63) <= value < (1 << 63):
                raise OverflowError("guest i64 overflow")
            stack[sp - 1] = value
        elif op == 16:
            pc = arg
        elif op == 17:
            sp -= 1
            if not stack[sp]: pc = arg
        elif op == 18:
            sp -= 1
            if stack[sp]: pc = arg
        elif op == 19:
            stack[sp] = locals_[depth * LOCALS + arg]; sp += 1
        elif op == 20:
            sp -= 1; locals_[depth * LOCALS + arg] = stack[sp]
        elif op == 21:
            sp -= 1; argument = stack[sp]
            returns[depth] = pc; depth += 1
            base = depth * LOCALS
            locals_[base:base + LOCALS] = [argument] + [0] * (LOCALS - 1)
            pc = arg
        elif op == 22:
            depth -= 1; pc = returns[depth]
        elif op == 23:
            stack[sp - 1] = memory[stack[sp - 1]]
        elif op == 24:
            sp -= 2; memory[stack[sp]] = stack[sp + 1]
        elif op == 30:
            stack[sp - 1] = -stack[sp - 1]
        elif op != 31:
            raise ValueError("invalid opcode")
    if depth or sp:
        raise ValueError("unbalanced guest stack")
    return {"registers": locals_[:LOCALS], "memory": memory, "steps": steps}


def make_tree():
    # Complete binary expression tree, depth 8, laid out in heap order.
    return [(0, i % 7 + 1) if i >= 255 else
            (3 if i >= 127 and i % 3 == 2 else 1 if i % 2 == 0 else 2, i)
            for i in range(511)]


def evaluate(tree, index=0, visits=None):
    if visits is None:
        visits = [0]
    visits[0] += 1
    op, value = tree[index]
    if op == 0:
        return value
    left = evaluate(tree, 2 * index + 1, visits)
    right = evaluate(tree, 2 * index + 2, visits)
    if op == 1: return left + right
    if op == 2: return left - right
    return left * right


def main():
    if len(sys.argv) != 4:
        raise SystemExit("usage: python_vm.py PROGRAM WARMUP SAMPLES")
    data = open(sys.argv[1], encoding="ascii").read().split()
    count = int(data[0])
    if count > CODE or len(data) != 1 + 2 * count:
        raise ValueError("invalid fixture")
    code = [(int(data[1 + 2*i]), int(data[2 + 2*i])) for i in range(count)]
    warmup, samples = map(int, sys.argv[2:])
    if warmup < 0 or samples <= 0:
        raise ValueError("invalid sample count")
    tree = make_tree()
    results = []
    for i in range(warmup + samples):
        start = time.perf_counter_ns()
        vm = run_vm(code)
        vm_ns = time.perf_counter_ns() - start
        start = time.perf_counter_ns()
        visits = [0]
        ast = evaluate(tree, 0, visits)
        ast_ns = time.perf_counter_ns() - start
        results.append({"vm": vm, "ast": ast, "ast_visits": visits[0], "vm_ns": vm_ns, "ast_ns": ast_ns})
    print(json.dumps(results, separators=(",", ":")))


if __name__ == "__main__":
    main()

"""Deterministic guest programs for the dispatch benchmark.

The assembler resolves labels once, before measurement. Each instruction is an
(opcode, signed immediate) pair. See README.md for the machine contract.
"""

OPS = ("HALT", "PUSH", "DROP", "DUP", "SWAP", "ADD", "SUB", "MUL", "DIV", "MOD",
       "EQ", "NE", "LT", "LE", "GT", "GE", "JMP", "JZ", "JNZ", "LOAD", "STORE",
       "CALL", "RET", "ALOAD", "ASTORE", "AND", "OR", "XOR", "SHL", "SHR", "NEG", "NOP")
OPCODE = {name: index for index, name in enumerate(OPS)}
MEMORY = 128
FRAMES = 64
LOCALS = 8
STACK = 1024
CODE = 512


class Assembler:
    def __init__(self):
        self.code = []
        self.labels = {}

    def label(self, name):
        if name in self.labels:
            raise ValueError(f"duplicate label: {name}")
        self.labels[name] = len(self.code)

    def emit(self, op, arg=0):
        if op not in OPCODE:
            raise ValueError(f"unknown opcode: {op}")
        self.code.append((OPCODE[op], arg))

    def assemble(self):
        code = [(op, self.labels[arg] if isinstance(arg, str) else arg) for op, arg in self.code]
        if len(code) > CODE:
            raise ValueError("program exceeds code capacity")
        return code


def fib(n=16):
    a = Assembler()
    e = a.emit
    e("PUSH", n); e("CALL", "fib"); e("STORE", 0); e("PUSH", n); e("STORE", 1); e("HALT")
    a.label("fib")
    e("LOAD", 0); e("PUSH", 2); e("LT"); e("JZ", "recur"); e("LOAD", 0); e("RET")
    a.label("recur")
    e("LOAD", 0); e("PUSH", 1); e("SUB"); e("CALL", "fib")
    e("LOAD", 0); e("PUSH", 2); e("SUB"); e("CALL", "fib"); e("ADD"); e("RET")
    return a.assemble()


def sieve(limit=64):
    a = Assembler()
    e = a.emit
    e("PUSH", 2); e("STORE", 0)  # candidate
    a.label("outer")
    e("LOAD", 0); e("PUSH", limit); e("LE"); e("JZ", "done")
    e("LOAD", 0); e("ALOAD"); e("JNZ", "next")
    e("LOAD", 1); e("PUSH", 1); e("ADD"); e("STORE", 1)
    e("LOAD", 0); e("LOAD", 0); e("MUL"); e("STORE", 2)
    a.label("mark")
    e("LOAD", 2); e("PUSH", limit); e("LE"); e("JZ", "next")
    e("LOAD", 2); e("PUSH", 1); e("ASTORE")
    e("LOAD", 2); e("LOAD", 0); e("ADD"); e("STORE", 2); e("JMP", "mark")
    a.label("next")
    e("LOAD", 0); e("PUSH", 1); e("ADD"); e("STORE", 0); e("JMP", "outer")
    a.label("done")
    e("LOAD", 1); e("STORE", 0); e("PUSH", limit); e("STORE", 1)
    e("PUSH", 0); e("STORE", 2); e("HALT")
    return a.assemble()


def sort_values(size=24):
    return [(17 * i + 11) % 31 for i in range(size)]


def sorting(size=24):
    a = Assembler()
    e = a.emit
    for i, value in enumerate(sort_values(size)):
        e("PUSH", i); e("PUSH", value); e("ASTORE")
    a.label("outer")
    e("LOAD", 0); e("PUSH", size); e("LT"); e("JZ", "done")
    e("PUSH", 0); e("STORE", 1)
    a.label("inner")
    e("LOAD", 1); e("PUSH", size - 1); e("LOAD", 0); e("SUB"); e("LT"); e("JZ", "next")
    e("LOAD", 1); e("ALOAD"); e("LOAD", 1); e("PUSH", 1); e("ADD"); e("ALOAD"); e("GT"); e("JZ", "keep")
    e("LOAD", 1); e("ALOAD"); e("STORE", 2)
    e("LOAD", 1); e("LOAD", 1); e("PUSH", 1); e("ADD"); e("ALOAD"); e("ASTORE")
    e("LOAD", 1); e("PUSH", 1); e("ADD"); e("LOAD", 2); e("ASTORE")
    a.label("keep")
    e("LOAD", 1); e("PUSH", 1); e("ADD"); e("STORE", 1); e("JMP", "inner")
    a.label("next")
    e("LOAD", 0); e("PUSH", 1); e("ADD"); e("STORE", 0); e("JMP", "outer")
    a.label("done")
    e("PUSH", 0); e("ALOAD"); e("STORE", 0)
    e("PUSH", size - 1); e("ALOAD"); e("STORE", 1)
    e("PUSH", size); e("STORE", 2); e("HALT")
    return a.assemble()


def exercise():
    """One compact guest exercises every opcode, including both branch outcomes."""
    a = Assembler(); e = a.emit
    e("NOP"); e("PUSH", 2); e("DUP"); e("ADD"); e("PUSH", 3); e("SWAP"); e("SUB"); e("NEG")
    e("PUSH", 6); e("MUL"); e("PUSH", 4); e("DIV"); e("PUSH", 2); e("MOD"); e("STORE", 0)
    e("PUSH", 7); e("PUSH", 3); e("AND"); e("PUSH", 8); e("OR"); e("PUSH", 2); e("XOR")
    e("PUSH", 1); e("SHL"); e("PUSH", 2); e("SHR"); e("STORE", 1)
    for op, x, y in (("EQ", 2, 2), ("NE", 2, 3), ("LT", 2, 3), ("LE", 3, 3), ("GT", 3, 2), ("GE", 3, 3)):
        e("PUSH", x); e("PUSH", y); e(op); e("JZ", "fail")
    e("PUSH", 0); e("JNZ", "fail"); e("PUSH", 1); e("JZ", "fail")
    e("PUSH", 0); e("JZ", "branch1"); e("JMP", "fail")
    a.label("branch1")
    e("PUSH", 1); e("JNZ", "branch2"); e("JMP", "fail")
    a.label("branch2")
    e("PUSH", 42); e("DROP"); e("PUSH", 5); e("CALL", "twice"); e("STORE", 2)
    e("PUSH", 7); e("LOAD", 2); e("ASTORE"); e("PUSH", 7); e("ALOAD"); e("STORE", 3)
    e("JMP", "done")
    a.label("twice"); e("LOAD", 0); e("PUSH", 2); e("MUL"); e("RET")
    a.label("fail"); e("PUSH", -999); e("STORE", 7)
    a.label("done"); e("HALT")
    return a.assemble()


PROGRAMS = {"fib": fib, "sieve": sieve, "sorting": sorting, "opcodes": exercise}


def expected(name):
    """Algorithm-level results, independent of bytecode execution."""
    memory = [0] * MEMORY
    if name == "fib":
        x, y = 0, 1
        for _ in range(16):
            x, y = y, x + y
        return [x, 16, 0, 0, 0, 0, 0, 0], memory
    if name == "sieve":
        for p in range(2, 65):
            if not memory[p]:
                for multiple in range(p * p, 65, p):
                    memory[multiple] = 1
        return [sum(not memory[n] for n in range(2, 65)), 64, 0, 0, 0, 0, 0, 0], memory
    if name == "sorting":
        data = sorted(sort_values())
        memory[:len(data)] = data
        return [data[0], data[-1], len(data), 0, 0, 0, 0, 0], memory
    if name == "opcodes":
        memory[7] = 10
        return [1, 4, 10, 10, 0, 0, 0, 0], memory
    raise ValueError(name)

#!/usr/bin/env python3
"""Runtime-sized AWFY adapter for CPython and PyPy.

Reuses the unmodified upstream benchmarks/Python/ modules from the pinned checkout.
Derived matched sweep helpers are covered by AWFY-LICENSE.md.
"""
import importlib
import json
import platform
import sys
import time


SIZE_LIMITS = {"sieve": 32 * 1024 * 1024, "queens": 12, "mandelbrot": 2800, "permute": 11}
FIXED_UPSTREAM_SIZES = {"queens": 8, "permute": 6}


def parse_int(text):
    try:
        value = int(text, 10)
    except (TypeError, ValueError):
        return None
    return value if str(value) == text else None


def board_checksum(board, n):
    if not isinstance(board, (list, tuple)) or len(board) != n:
        raise RuntimeError("invalid queen board")
    checksum = 0
    columns = maxs = mins = 0
    for row, col in enumerate(board):
        if type(col) is not int or col < 0 or col >= n:
            raise RuntimeError("invalid queen board")
        col_bit = 1 << col
        max_bit = 1 << (row + col)
        min_bit = 1 << (row + n - 1 - col)
        if (columns & col_bit) or (maxs & max_bit) or (mins & min_bit):
            raise RuntimeError("invalid queen board")
        columns |= col_bit
        maxs |= max_bit
        mins |= min_bit
        checksum += (row + 1) * (col + 1)
    return checksum


def matched_queens(n):
    checksum = 0
    for _ in range(10):
        rows = [True] * n
        maxs = [True] * (2 * n)
        mins = [True] * (2 * n)
        queens_board = [-1] * n

        def place(col):
            for row in range(n):
                mx = col + row
                mn = col + n - 1 - row
                if rows[row] and maxs[mx] and mins[mn]:
                    queens_board[row] = col
                    rows[row] = maxs[mx] = mins[mn] = False
                    if col + 1 == n or place(col + 1):
                        return True
                    rows[row] = maxs[mx] = mins[mn] = True
            return False

        if not place(0):
            return 0, checksum
        checksum += board_checksum(queens_board, n)
    return 1, checksum


def stable(times):
    count = len(times)
    if count < 150 or count % 50 != 0:
        return False
    medians = []
    for start in range(count - 150, count, 50):
        window = sorted(times[start:start + 50])
        medians.append((window[24] + window[25]) / 2.0)
    return max(medians) <= min(medians) * 1.10


def detect_jit():
    if platform.python_implementation() == "PyPy":
        info = getattr(sys, "pypy_translation_info", {})
        return bool(info.get("translation.jit", False))
    jit_mod = getattr(sys, "_jit", None)
    if jit_mod is not None and hasattr(jit_mod, "is_enabled"):
        return bool(jit_mod.is_enabled())
    return False


def permute(workload, size, variant):
    if variant == "upstream":
        value = workload.benchmark()
        original = [0] * size
    else:
        original = list(range(size))
        workload._count = 0
        workload._v = original.copy()
        workload._permute(size)
        value = workload._count
    if workload._v != original:
        raise RuntimeError("Permute did not restore its array")
    return value


def main():
    args = sys.argv[1:]
    if len(args) not in (7, 8, 10):
        raise SystemExit("invalid workload, size, oracle, or iteration count")
    upstream, name, variant, size_text, expected_text, warmup_text, samples_text = args[:7]
    mode = args[7] if len(args) >= 8 else None
    probe_size = parse_int(args[8]) if len(args) == 10 else None
    probe_expected = parse_int(args[9]) if len(args) == 10 else None

    limit = SIZE_LIMITS.get(name)
    size = parse_int(size_text)
    fixed_size = FIXED_UPSTREAM_SIZES.get(name) if variant == "upstream" else None
    expected = parse_int(expected_text)
    max_warmup = parse_int(warmup_text)
    samples = parse_int(samples_text)

    if (mode not in (None, "--verify-only", "--probe") or
            (mode == "--probe" and (len(args) != 10 or probe_size is None or probe_size < 1 or
                                    probe_size > (limit or 0) or probe_expected is None or
                                    (fixed_size is not None and probe_size != fixed_size))) or
            (mode != "--probe" and len(args) > 8) or
            limit is None or variant not in ("upstream", "matched") or
            size is None or size < 1 or size > limit or
            expected is None or max_warmup is None or max_warmup < 1 or
            samples is None or samples < 1 or
            (fixed_size is not None and size != fixed_size)):
        raise SystemExit("invalid workload, size, oracle, or iteration count")

    sys.path.insert(0, upstream)
    module = importlib.import_module(name)
    workload = getattr(module, name.title())()

    upstream_board_sum = 0
    boards_verified = 0
    if name == "queens" and variant == "upstream":
        orig_queens = workload.queens

        def checked_queens():
            nonlocal upstream_board_sum, boards_verified
            solved = orig_queens()
            if solved is True:
                upstream_board_sum += board_checksum(workload._queen_rows, 8)
                boards_verified += 1
            return solved

        workload.queens = checked_queens

    def kernel(n):
        nonlocal upstream_board_sum, boards_verified
        if name == "sieve":
            flags = [True] * n if variant == "upstream" else bytearray(b"\1") * n
            value = workload._sieve(flags, n)
            return value, value
        if name == "mandelbrot":
            value = workload._mandelbrot(n)
            return value, value
        if name == "permute":
            value = permute(workload, n, variant)
            return value, value
        if variant == "upstream":
            upstream_board_sum = 0
            boards_verified = 0
            value = int(workload.benchmark() is True and boards_verified == 10)
            return value, upstream_board_sum
        return matched_queens(n)

    sink = 2166136261

    def check(value, checksum, oracle=expected, input_size=size):
        nonlocal sink
        if type(value) is not int or value != oracle:
            raise RuntimeError(f"oracle mismatch: expected {oracle}, got {value}")
        sink = (((sink ^ checksum) * 16777619) ^ input_size) & 0xffffffff

    def timed():
        start = time.perf_counter_ns()
        value, checksum = kernel(size)
        elapsed = time.perf_counter_ns() - start
        check(value, checksum)
        return elapsed

    if mode == "--verify-only":
        value, checksum = kernel(size)
        check(value, checksum)
        sys.stdout.write(json.dumps({"result": value, "sink": sink}) + "\n")
        sys.stdout.flush()
        return

    first = timed()
    sys.stdout.write(json.dumps({"result": expected, "first_ns": first}) + "\n")
    sys.stdout.flush()

    warmup = [first]
    reached = False
    while len(warmup) < max_warmup and not reached:
        warmup.append(timed())
        reached = stable(warmup)

    pre_val, pre_sum = kernel(size)
    check(pre_val, pre_sum)

    steady = [timed() for _ in range(samples)]

    last_val, last_sum = kernel(size)
    check(last_val, last_sum)

    probe = None
    if mode == "--probe":
        p_val, p_sum = kernel(probe_size)
        previous_sink = sink
        check(p_val, p_sum, probe_expected, probe_size)
        probe = {
            "size": probe_size,
            "result": p_val,
            "checksum": p_sum,
            "previous_sink": previous_sink,
            "sink": sink,
        }

    runtime_info = {
        "engine": platform.python_implementation(),
        "version": " ".join(sys.version.split()),
        "python_version": platform.python_version(),
        "jit_enabled": detect_jit(),
        "flags": {
            "isolated": bool(sys.flags.isolated),
            "dont_write_bytecode": bool(sys.flags.dont_write_bytecode),
            "optimize": int(sys.flags.optimize),
        },
    }
    sys.stdout.write(json.dumps({
        "result_final": last_val,
        "warmup_ns": warmup,
        "warmup_stable": reached,
        "steady_ns": steady,
        "sink": sink,
        "probe": probe,
        "runtime": runtime_info,
    }) + "\n")
    sys.stdout.flush()


if __name__ == "__main__":
    main()

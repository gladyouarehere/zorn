"""Independent kernel oracles and scaling analysis for the AWFY size sweep."""
import math
import statistics
from pathlib import Path

SIZES = {
    "sieve": (5_000, 50_000, 500_000, 5_000_000, 32 * 1024**2),
    "queens": (4, 8, 10, 12),
    "mandelbrot": (130, 220, 500, 1000),
    "permute": (6, 7, 8),
}
WORK_UNITS = {
    "sieve": "flag_operations",
    "queens": "candidate_row_checks",
    "mandelbrot": "escape_iterations",
    "permute": "permute_calls",
}


def sieve_oracle(size):
    # Odd-only sieve indexed by i // 2, starting each prime at its square.
    # The timed kernels mark all multiples starting at twice every prime.
    odd = bytearray(b"\1") * ((size + 1) // 2)
    odd[0] = 0  # 1 is not prime.
    for prime in range(3, math.isqrt(size) + 1, 2):
        if odd[prime // 2]:
            start = prime * prime // 2
            odd[start::prime] = bytes((len(odd) - 1 - start) // prime + 1)
    count = odd.count(1) + (size >= 2)
    marks = max(0, size // 2 - 1)
    marks += sum(size // (2 * index + 1) - 1 for index, flag in enumerate(odd) if flag)
    return count, size + (size - 1) + marks  # fills, reads, and marking stores


def queens_oracle(size):
    # Bit masks encode rows and the diagonals projected onto the next column.
    board = (1 << size) - 1
    checks = 0

    def search(rows, descending, ascending):
        nonlocal checks
        if rows == board:
            return True
        free = board & ~(rows | descending | ascending)
        previous_row = 0
        while free:
            row = free & -free
            checks += row.bit_length() - previous_row
            if search(rows | row, (descending | row) << 1, (ascending | row) >> 1):
                return True
            previous_row = row.bit_length()
            free ^= row
        checks += size - previous_row
        return False

    solved = search(0, 0, 0)
    # The benchmark short-circuits on failure and otherwise solves ten boards.
    return int(solved), checks * (10 if solved else 1)


def mandelbrot_oracle(size):
    # Independently sum the weight of each escaped bit in its output byte.
    columns = [(2.0 * x / size - 1.5, 1 << (7 - x % 8)) for x in range(size)]
    checksum = iterations = 0
    for y in range(size):
        imaginary = 2.0 * y / size - 1.0
        for real, weight in columns:
            zr = zi = 0.0
            for step in range(1, 51):
                # AWFY's imaginary update uses the new real component.
                zr = zr * zr - zi * zi + real
                zi = 2.0 * zr * zi + imaginary
                if zr * zr + zi * zi > 4:
                    checksum += weight
                    break
            iterations += step
    return checksum, iterations


def permute_oracle(size):
    # permute(k) calls permute(k - 1) k + 1 times, so depth d of the recursion
    # holds (size + 1)! / (size + 1 - d)! calls, a falling factorial.
    calls = sum(math.perm(size + 1, depth) for depth in range(size + 1))
    return calls, calls


ORACLES = {"sieve": sieve_oracle, "queens": queens_oracle, "mandelbrot": mandelbrot_oracle,
           "permute": permute_oracle}


def data_caches(cpu):
    caches = []
    for cache in sorted(Path(f"/sys/devices/system/cpu/cpu{cpu}/cache").glob("index*")):
        try:
            kind = (cache / "type").read_text().strip()
            if kind not in ("Data", "Unified"):
                continue
            level = int((cache / "level").read_text())
            size = (cache / "size").read_text().strip()
        except OSError:
            continue
        scale = {"K": 1024, "M": 1024**2}
        capacity = int(size[:-1]) * scale[size[-1]] if size[-1] in scale else int(size)
        caches.append({"level": level, "type": kind, "capacity_bytes": capacity})
    return caches


def scaling_report(points, languages, caches):
    work = [point["work_units"] for point in points]
    fits = {}
    for lang in languages:
        times = [point["median_ns"][lang] for point in points]
        slope, intercept = statistics.linear_regression(work, times)
        residual = sum((y - (intercept + slope * x)) ** 2 for x, y in zip(work, times))
        mean = statistics.mean(times)
        total = sum((y - mean) ** 2 for y in times)
        fits[lang] = {
            "intercept_ns": intercept,
            "ns_per_work_unit": slope,
            "r_squared": 1 - residual / total if total else None,
        }

    intervals = []
    for start, end in zip(points, points[1:]):
        lo, hi = start["working_set_bytes"], end["working_set_bytes"]
        work_delta = end["work_units"] - start["work_units"]
        intervals.append({
            "from_size": start["size"],
            "to_size": end["size"],
            "crossed_cache_levels": None if lo is None or not caches else sorted({
                cache["level"] for cache in caches if lo <= cache["capacity_bytes"] < hi
            }),
            "ns_per_work_unit": {
                lang: (end["median_ns"][lang] - start["median_ns"][lang]) / work_delta for lang in languages
            },
        })
    return fits, intervals

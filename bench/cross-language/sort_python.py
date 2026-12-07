"""Pure Python kernels for the cross-language sorting and searching benchmark."""
import json
import sys
import time

MASK = 0xffffffff


def quick(a, lo, hi):
    if hi - lo < 2:
        return
    pivot = a[lo + (hi - lo) // 2]
    lt = i = lo
    gt = hi
    while i < gt:
        if a[i] < pivot:
            a[lt], a[i] = a[i], a[lt]
            lt += 1
            i += 1
        elif a[i] > pivot:
            gt -= 1
            a[i], a[gt] = a[gt], a[i]
        else:
            i += 1
    quick(a, lo, lt)
    quick(a, gt, hi)


def merge_sort(a, buf):
    n = len(a)
    width = 1
    while width < n:
        start = 0
        while start < n:
            mid = min(start + width, n)
            end = min(mid + width, n)
            left, right, out = start, mid, start
            while left < mid and right < end:
                if a[left] <= a[right]:
                    buf[out] = a[left]
                    left += 1
                else:
                    buf[out] = a[right]
                    right += 1
                out += 1
            while left < mid:
                buf[out] = a[left]
                left += 1
                out += 1
            while right < end:
                buf[out] = a[right]
                right += 1
                out += 1
            start = end
        a, buf = buf, a
        width *= 2
    return a


def sift(a, root, end):
    while root * 2 + 1 < end:
        child = root * 2 + 1
        if child + 1 < end and a[child] < a[child + 1]:
            child += 1
        if a[root] >= a[child]:
            return
        a[root], a[child] = a[child], a[root]
        root = child


def heap_sort(a):
    start = len(a) // 2
    while start:
        start -= 1
        sift(a, start, len(a))
    end = len(a)
    while end > 1:
        end -= 1
        a[0], a[end] = a[end], a[0]
        sift(a, 0, end)


def radix_sort(a, buf, is_text):
    for p in range(10 if is_text else 4):
        count = [0] * 256
        for x in a:
            digit = ord(x[9 - p]) if is_text else ((x + (1 << 31)) >> (p * 8)) & 255
            count[digit] += 1
        position = 0
        for d in range(256):
            length = count[d]
            count[d] = position
            position += length
        for x in a:
            digit = ord(x[9 - p]) if is_text else ((x + (1 << 31)) >> (p * 8)) & 255
            buf[count[digit]] = x
            count[digit] += 1
        a, buf = buf, a
    return a


def searches(a, answers, is_text):
    n = len(a)
    for q in range(n):
        key = a[(q * 7919) % n] if q % 2 == 0 else "~~~~~~~~~~" if is_text else 2147483648
        lo, hi = 0, n
        while lo < hi:
            mid = lo + (hi - lo) // 2
            if a[mid] < key:
                lo = mid + 1
            else:
                hi = mid
        answers[q] = lo


def verify(a, answers, is_text, expected):
    xor = total = 0
    for i, value in enumerate(a):
        if i and a[i - 1] > value:
            raise ValueError(f"not sorted at {i}")
        data = value.encode("ascii") if is_text else (value + (1 << 31)).to_bytes(4, "little")
        h = 2166136261
        for byte in data:
            h = ((h ^ byte) * 16777619) & MASK
        xor ^= h
        total = (total + h) & MASK
        if answers is not None:
            answer = answers[i]
            if i % 2:
                if answer != len(a):
                    raise ValueError("missing key found")
            else:
                key = a[(i * 7919) % len(a)]
                if answer >= len(a) or a[answer] != key or (answer and a[answer - 1] >= key):
                    raise ValueError("invalid lower bound")
    actual = (xor << 32) | total
    if actual != expected:
        raise ValueError(f"permutation mismatch: {actual} != {expected}")


def main():
    kind, algorithm, path, warmup, samples, expected = sys.argv[1:]
    is_text = kind == "string"
    with open(path, encoding="ascii") as data:
        source = [line.rstrip("\n") if is_text else int(line) for line in data]
    n = len(source)
    times = []
    for iteration in range(int(warmup) + int(samples)):
        a = source.copy()
        buf = [None] * n
        answers = [0] * n if algorithm == "binary_search" else None
        start = time.perf_counter_ns()
        if algorithm == "quicksort":
            quick(a, 0, n)
        elif algorithm == "mergesort":
            a = merge_sort(a, buf)
        elif algorithm == "heapsort":
            heap_sort(a)
        elif algorithm == "radix":
            a = radix_sort(a, buf, is_text)
        elif algorithm == "binary_search":
            searches(a, answers, is_text)
        else:
            raise ValueError("unknown algorithm")
        elapsed = time.perf_counter_ns() - start
        verify(a, answers, is_text, int(expected))
        if iteration >= int(warmup):
            times.append(elapsed)
    print(json.dumps({"checksum": expected, "ns_per_step": times}))


if __name__ == "__main__":
    main()

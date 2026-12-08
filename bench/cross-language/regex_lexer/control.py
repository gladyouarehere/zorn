"""Python re control: python3 -IB control.py PATTERN INPUT prints LINES MATCHED LINESUM 0 NS."""
import re
import sys
import time


def main():
    if len(sys.argv) != 3:
        sys.exit(2)
    try:
        with open(sys.argv[1], 'rb') as f:
            pattern = f.read()
        with open(sys.argv[2], 'rb') as f:
            data = f.read()
    except OSError:
        sys.exit(2)
    start = time.perf_counter_ns()
    search = re.compile(pattern).search
    n = len(data)
    lines = matched = linesum = 0
    pos = 0
    while pos < n:
        end = data.find(b'\n', pos)
        if end < 0:
            end = n
        lines += 1
        if search(data[pos:end]):
            matched += 1
            linesum += lines
        pos = end + 1
    elapsed = time.perf_counter_ns() - start
    sys.stdout.write(f'{lines} {matched} {linesum} 0 {elapsed}\n')


if __name__ == '__main__':
    main()

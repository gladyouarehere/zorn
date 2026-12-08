#!/usr/bin/env python3
import json
import os
from pathlib import Path
import sys
import time

trace = Path(sys.argv[1])
host = int(sys.argv[2])


def frames():
    # Ignore a line still being appended by the provider.
    data = trace.read_text().rsplit('\n', 1)[0]
    return [record for line in data.splitlines()
            if (record := json.loads(line))['stage'] == 'window_frame']


def alive():
    os.kill(host, 0)


# The first presentation starts the warmup; the measured interval is fixed in
# monotonic wall time, so pauses or missing trace records reduce throughput.
deadline = time.monotonic() + 10
while not (initial := frames()):
    alive()
    assert time.monotonic() < deadline, 'no first native presentation'
    time.sleep(.02)
deadline = time.monotonic() + 6
worker = initial[-1]['pid']
start = initial[-1]['present_ns'] + 1_000_000_000
end = start + 3_000_000_000
while time.monotonic_ns() < end + 200_000_000:
    alive()
    assert time.monotonic() < deadline, 'presentation measurement timed out'
    time.sleep(.02)
observed = [f for f in frames() if f['pid'] == worker and start <= f['present_ns'] < end]
assert all(f['width'] == 320 and f['height'] == 180 for f in observed), 'unexpected source dimensions'
timestamps = [f['present_ns'] for f in observed]
assert all(a < b for a, b in zip(timestamps, timestamps[1:])), 'presentation timestamps not ordered'
fps = len(observed) / 3.0
print(f'320x180 default animated view: {len(observed)} native presentations in 3.000s '
      f'after 1.000s warmup, {fps:.2f} displayed fps (provider CLOCK_MONOTONIC trace)', flush=True)
assert fps >= 30.0, f'default view missed 30 fps: {fps:.2f}'

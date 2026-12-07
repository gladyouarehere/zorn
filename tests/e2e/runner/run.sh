#!/bin/sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
python3 -B "$here/test_runner.py"

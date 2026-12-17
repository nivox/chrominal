#!/usr/bin/env bash
set -euo pipefail

cargo build --offline --release --bin chrominal --example perf_driver

DRIVER="target/release/examples/perf_driver"
SCRIPT="${1:-tools/scenarios/open_and_scroll.txt}"

echo "--- Mode 1: local_t (200x55 = 2000x1100, local_fs=true) ---"
"$DRIVER" --fixture hn --local-fs true --script "$SCRIPT" --out-dir target/perf/local_t

echo "--- Mode 2: ssh_inline (200x55 = 2000x1100, local_fs=false) ---"
"$DRIVER" --fixture hn --local-fs false --script "$SCRIPT" --out-dir target/perf/ssh_inline

echo "--- Mode 3: whole_frame (200x55 = 2000x1100, --whole-frame) ---"
"$DRIVER" --fixture hn --local-fs true --script "$SCRIPT" --out-dir target/perf/whole_frame -- --whole-frame

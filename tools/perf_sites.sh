#!/usr/bin/env bash
set -euo pipefail

TAG="${1:-baseline}"
SCRIPT="${2:-tools/scenarios/scroll_burst.txt}"
OUT_BASE="target/perf/sites/${TAG}"

cargo build --offline --release --bin chrominal --example perf_driver

DRIVER="target/release/examples/perf_driver"

run_site() {
  local name="$1"
  local url="$2"
  echo ""
  echo "=== [${TAG}] ${name} (${url}) ==="
  "$DRIVER" \
    --url "$url" \
    --local-fs true \
    --script "$SCRIPT" \
    --out-dir "${OUT_BASE}/${name}" \
    -- --scale 2
}

run_site "hn" "https://news.ycombinator.com"
run_site "reddit" "https://www.reddit.com"
run_site "commercetools" "https://docs.commercetools.com"
run_site "youtube" "https://www.youtube.com/watch?v=dQw4w9WgXcQ"

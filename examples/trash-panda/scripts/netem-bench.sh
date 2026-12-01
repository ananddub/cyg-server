#!/usr/bin/env sh
# Prediction under jitter / loss: runs test/netem.bench.mjs inside an unprivileged network namespace
# whose loopback carries `tc netem`, so the real server, headless Chrome (WebRTC) and the native
# cyg-client (raw UDP) all see it. No root needed (`unshare -rn`).
#
#   sh scripts/netem-bench.sh "delay 40ms 20ms"       # jitter
#   sh scripts/netem-bench.sh "loss 3%"               # loss
#   sh scripts/netem-bench.sh ""                      # no impairment (baseline)
set -eu
cd "$(dirname "$0")/../client"
netem="${1-}"
exec unshare -rn sh -c '
  ip link set lo up
  [ -z "$1" ] || tc qdisc add dev lo root netem $1
  export BENCH_LABEL="${1:-clean}" BENCH_SKIP_BUILD="${BENCH_SKIP_BUILD:-1}" CARGO_NET_OFFLINE=true
  exec node --import ./test/ts-register.mjs test/netem.bench.mjs
' sh "$netem"

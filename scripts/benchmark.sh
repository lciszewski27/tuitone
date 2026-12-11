#!/usr/bin/env bash
# Reproduce the numbers in README's "Performance & footprint" section.
#
# Usage: scripts/benchmark.sh [path-to-tuitone-binary]
# The binary defaults to target/release/tuitone (run `cargo build --release`
# first). TUI memory is sampled via /proc/<pid>/smaps_rollup (PSS/RSS)
# while the app sits idle in a pty (Linux only for that part).
set -u

BIN="${1:-target/release/tuitone}"
cd "$(dirname "$0")/.." || exit 1

if [ ! -x "$BIN" ]; then
  echo "error: $BIN not found or not executable (build it first: cargo build --release)" >&2
  exit 1
fi
BIN="$(cd "$(dirname "$BIN")" && pwd)/$(basename "$BIN")"

echo "== tuitone benchmark (informational, single machine) =="
uname -srm 2>/dev/null || true
grep -m1 "model name" /proc/cpuinfo 2>/dev/null | cut -d: -f2- | sed 's/^/CPU:/' || true
echo "binary: $BIN ($(du -h "$BIN" | cut -f1))"

echo
echo '-- CLI spawn latency (tuitone --help, 15 runs, median) --'
python3 - "$BIN" <<'PY'
import subprocess, sys, time, statistics
bin = sys.argv[1]
ts = []
for _ in range(15):
    t0 = time.perf_counter()
    subprocess.run([bin, "--help"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
    ts.append((time.perf_counter() - t0) * 1000)
print(f"median {statistics.median(ts):.0f} ms  min {min(ts):.0f} ms  (process spawn + clap parse + dynamic linking)")
PY

if [ "$(uname -s)" = "Linux" ] && command -v script >/dev/null && command -v pgrep >/dev/null; then
  echo
  echo "-- TUI idle memory (Linux, /proc smaps_rollup PSS/RSS, median of ~9 s) --"
  for mode in "--no-player" ""; do
    script -qec "$BIN $mode" /dev/null >/dev/null 2>&1 &
    script_pid=$!
    sleep 1
    rss="" pss=""
    for _ in $(seq 1 18); do
      pid="$(pgrep -x tuitone | head -1)"
      [ -n "$pid" ] || break
      r="$(awk '/^Rss:/{print $2}' "/proc/$pid/smaps_rollup" 2>/dev/null)"
      p="$(awk '/^Pss:/{print $2}' "/proc/$pid/smaps_rollup" 2>/dev/null)"
      [ -n "$r" ] && rss="$rss $r"
      [ -n "$p" ] && pss="$pss $p"
      sleep 0.5
    done
    pid="$(pgrep -x tuitone | head -1)"
    if [ -n "$pid" ]; then
      kill -TERM "$pid" 2>/dev/null
      sleep 1
      kill -0 "$pid" 2>/dev/null && kill -KILL "$pid" 2>/dev/null
    fi
    kill "$script_pid" 2>/dev/null
    wait "$script_pid" 2>/dev/null || true
    if [ -n "$mode" ]; then label="$mode"; else label="libmpv idle"; fi
    python3 -c "
import statistics, sys
rss=[int(x) for x in '''$rss'''.split()]; pss=[int(x) for x in '''$pss'''.split()]
if pss:
    print(f'$label: PSS median {statistics.median(pss)/1024:.0f} MiB (min {min(pss)/1024:.0f}, max {max(pss)/1024:.0f}) | RSS median {statistics.median(rss)/1024:.0f} MiB')
else:
    print('$label: no samples collected')
"
    sleep 1
  done
else
  echo "(TUI memory sampling needs Linux + script + pgrep — skipped)"
fi

echo
echo '-- provider smoke: tuitone search queen -n 5 (network round-trip dominates) --'
start=$(date +%s%N)
"$BIN" search "queen" -n 5 >/dev/null 2>&1 && echo "exit ok" || echo "search failed (offline?)"
end=$(date +%s%N)
echo "elapsed: $(( (end - start) / 1000000 )) ms"

echo
echo '-- test suite (compile excluded; use cargo test --locked) --'
cargo test --locked 2>/dev/null | grep "test result" || true

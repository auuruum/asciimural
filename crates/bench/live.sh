#!/usr/bin/env bash
# Runs the real daemon on the current Wayland session for a few seconds per
# case and reports CPU use, memory and fps per screen. Mouse is off so the
# numbers don't depend on where the cursor is.
#
#   crates/bench/live.sh [seconds-per-case] [name-filter-regex]
#
# ASCIIMURAL_BIN picks another build, to compare with an older commit.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
bin=${ASCIIMURAL_BIN:-$root/target/release/asciimural}
secs=${1:-20}
filter=${2:-}
warm=5

if pgrep -x asciimural >/dev/null; then
  echo "an asciimural daemon is already running; stop it first" >&2
  exit 1
fi

tmp=$(mktemp -d)
pid=
stop_daemon() {
  [[ -n $pid ]] || return 0
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  pid=
}
trap 'stop_daemon; rm -rf "$tmp"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
tck=$(getconf CLK_TCK)

cpu_ticks() { awk '{print $14 + $15}' "/proc/$1/stat"; }

run() { # name renderer wallpaper extra-screen-toml
  local name=$1 renderer=$2 wallpaper=$3 extra=${4:-}
  [[ -z $filter || $name =~ $filter ]] || return 0
  cat >"$tmp/config.toml" <<EOF
renderer = "$renderer"
[playback]
pause_behind_fullscreen = false
save_battery = false
fps_cap = 60
[mouse]
mode = "off"
[screens.default]
wallpaper = "$wallpaper"
effects = []
$extra
EOF
  RUST_LOG=asciimural_daemon=debug,asciimural_platform=info \
    "$bin" daemon --config "$tmp/config.toml" >"$tmp/log" 2>&1 &
  pid=$!
  sleep "$warm"
  local t0 c0 t1 c1
  t0=$(date +%s.%N); c0=$(cpu_ticks "$pid")
  sleep "$secs"
  t1=$(date +%s.%N); c1=$(cpu_ticks "$pid")
  local rss hwm threads pss
  rss=$(awk '/VmRSS/{print $2}' "/proc/$pid/status")
  pss=$(awk '/^Pss:/{print $2}' "/proc/$pid/smaps_rollup")
  hwm=$(awk '/VmHWM/{print $2}' "/proc/$pid/status")
  threads=$(awk '/Threads/{print $2}' "/proc/$pid/status")
  stop_daemon
  local cpu
  cpu=$(awk -v a="$c0" -v b="$c1" -v t0="$t0" -v t1="$t1" -v k="$tck" 'BEGIN{print (b-a)/k/(t1-t0)*100}')
  # The daemon reports fps every 10 s; drop the first report (start-up).
  local fps
  fps=$( (grep -E ': [0-9.]+ fps' "$tmp/log" || true) | tail -n +4 |
    sed -E 's/.* ([A-Za-z0-9-]+): ([0-9.]+) fps.*/\1 \2/' |
    awk '{s[$1]+=$2; n[$1]++} END {for (k in s) printf "%s=%.1f ", k, s[k]/n[k]}')
  [ -n "$fps" ] || fps="(no reports: idle)"
  local gpu
  gpu=$(grep -oE 'using [A-Z]+ renderer|falling back.*' "$tmp/log" | tail -1 || true)
  printf '%-36s cpu %5.1f%%  rss %4d MiB  pss %4d MiB  peak %4d MiB  thr %2d  fps %s %s\n' \
    "$name" "$cpu" $((rss / 1024)) $((pss / 1024)) $((hwm / 1024)) "$threads" "$fps" "${gpu:+[$gpu]}"
  if grep -qE 'ERROR|panicked' "$tmp/log"; then
    grep -E 'ERROR|panicked' "$tmp/log" | head -3 | sed 's/^/    /'
  fi
}

ex=${ASCIIMURAL_EXAMPLES:-$root/examples}
for r in auto cpu gpu; do
  run "moon static ($r)" "$r" moon
  run "fire.asc frames 12fps ($r)" "$r" fire
  run "script fire 30fps @12px ($r)" "$r" "$ex/scripts/fire.asc"
  run "script planet 30fps @12px ($r)" "$r" "$ex/scripts/planet.asc"
  run "shader fire 30fps @12px ($r)" "$r" "$ex/shaders/fire.asc"
  run "shader planet 30fps @12px ($r)" "$r" "$ex/shaders/planet.asc"
  run "script planet 60fps @6px ($r)" "$r" "$ex/scripts/planet.asc" \
    $'character_size = 6\nfps = 60'
done

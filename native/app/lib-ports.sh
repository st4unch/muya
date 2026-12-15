# Shared by run-dev.sh and the verify scripts that start an opencode service under a throwaway HOME.
# claim_port <low> <span>: prints a TCP port in [low, low+span) that nothing listens on and that no other run has claimed.
# Parallel runs (native/scripts/gate.sh) used to pick `RANDOM % 900` and could draw the same port. A claim is a directory
# /tmp/muya-port-claim.<port> holding the claimer's PID; a claim whose PID is gone is taken over.
# release_port <port>: drops this run's claim.
claim_port() {
  local low=$1 span=$2 p i d
  for i in $(seq 200); do
    p=$((low + RANDOM % span)); d=/tmp/muya-port-claim.$p
    if ! mkdir "$d" 2>/dev/null; then
      kill -0 "$(cat "$d/pid" 2>/dev/null)" 2>/dev/null && continue   # a live run holds it
      rm -rf "$d"; mkdir "$d" 2>/dev/null || continue
    fi
    echo $$ > "$d/pid"
    if nc -z 127.0.0.1 "$p" 2>/dev/null; then rm -rf "$d"; continue; fi   # something else listens there
    echo "$p"; return 0
  done
  return 1
}
release_port() { [ -n "${1:-}" ] && rm -rf "/tmp/muya-port-claim.$1"; return 0; }

#!/usr/bin/env bash
# muya-verify: headless
# The MCP gateway reaches a remote MCP server on the INTERNAL network: a real DNS name that resolves to this Mac's own
# private LAN address, served over HTTPS with a bearer token from the vault (fix/gateway-operator-private-egress).
# A throwaway stack (own HOME, own sockets, test-hooks debug muyad) is driven over its control socket and the sidecar.
#   a) operator server: discovery finds the stand-in's tool and a call through the gateway answers
#   b) client relay: Move to Muya, Move Back, then `muya-ssh-mcp --client-server <name>` lists and calls the tool
#   c) a name that resolves to cloud metadata (169.254.169.254) is refused, and the relay passes on egress_blocked
#   d) an agent-added server on the internal name stays pending and contacts nothing until Approve, then works
#
# Needs, from the environment (nothing here changes the keychain):
#   MUYA_EGRESS_TLS_DIR  a folder with ca.pem, leaf.pem, leaf-key.pem: the leaf covers MUYA_EGRESS_HOST and its CA is
#                        trusted by this Mac (the gateway uses the system trust store). `--make-tls DIR` writes such a
#                        folder and prints the one `security` command that trusts the CA; `--drop-tls DIR` untrusts it.
#   MUYA_EGRESS_HOST     optional: a name that resolves to the private address (default <ip-with-dashes>.sslip.io)
#   MUYA_EGRESS_DENIED   optional: a name that resolves to 169.254.169.254 (default 169-254-169-254.sslip.io)
# MUYA_EGRESS_TLS_DIR unset: one SKIP line and exit 0, so the pre-release gate stays usable on a Mac without the test CA.
# Set, but missing files, an untrusted CA or a name that does not resolve as required: FAIL with the reason.
# Stops only the pids it started. No kill-by-name.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."          # native/
NATIVE=$PWD
HERE=$NATIVE/app

private_ip() {
  local ip
  for ifc in $(ifconfig -l); do
    ip=$(ipconfig getifaddr "$ifc" 2>/dev/null) || continue
    case "$ip" in 10.*|192.168.*|172.1[6-9].*|172.2[0-9].*|172.3[01].*) echo "$ip"; return 0 ;; esac
  done
  return 1
}

if [ "${1:-}" = --make-tls ] || [ "${1:-}" = --drop-tls ]; then
  DIR=${2:?usage: $0 --make-tls|--drop-tls DIR}
  if [ "$1" = --drop-tls ]; then
    echo "Run this to untrust the test CA (it asks for your password):"
    echo "  security remove-trusted-cert '$DIR/ca.pem' && security delete-certificate -c 'Muya egress test CA' ~/Library/Keychains/login.keychain-db"
    exit 0
  fi
  IP=$(private_ip) || { echo "no private IPv4 address on this Mac"; exit 1; }
  HOST=${MUYA_EGRESS_HOST:-${IP//./-}.sslip.io}
  mkdir -p "$DIR" && chmod 700 "$DIR"
  openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=Muya egress test CA" \
    -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" \
    -keyout "$DIR/ca-key.pem" -out "$DIR/ca.pem" 2>/dev/null
  openssl req -newkey rsa:2048 -nodes -subj "/CN=$HOST" -keyout "$DIR/leaf-key.pem" -out "$DIR/leaf.csr" 2>/dev/null
  printf 'subjectAltName=DNS:%s\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n' "$HOST" > "$DIR/leaf.ext"
  openssl x509 -req -in "$DIR/leaf.csr" -CA "$DIR/ca.pem" -CAkey "$DIR/ca-key.pem" -CAcreateserial -days 2 \
    -extfile "$DIR/leaf.ext" -out "$DIR/leaf.pem" 2>/dev/null
  rm -f "$DIR/ca-key.pem"   # nothing else can ever be signed with this CA
  echo "TLS folder ready for $HOST. Trust the CA once (it asks for your password):"
  echo "  security add-trusted-cert -r trustRoot -p ssl -k ~/Library/Keychains/login.keychain-db '$DIR/ca.pem'"
  exit 0
fi

fails=0
ok() { echo "PASS $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }

TLS=${MUYA_EGRESS_TLS_DIR:-}
if [ -z "$TLS" ]; then
  echo "SKIP private egress: MUYA_EGRESS_TLS_DIR is not set (make a trusted TLS folder with --make-tls DIR, then rerun)"; exit 0
fi
if [ ! -f "$TLS/leaf.pem" ] || [ ! -f "$TLS/leaf-key.pem" ]; then
  bad "MUYA_EGRESS_TLS_DIR must name a folder with leaf.pem and leaf-key.pem (make one with --make-tls DIR)"; exit 1
fi
IP=$(private_ip) || { bad "this Mac has no private IPv4 address to serve the stand-in on"; exit 1; }
HOST=${MUYA_EGRESS_HOST:-${IP//./-}.sslip.io}
DENIED=${MUYA_EGRESS_DENIED:-169-254-169-254.sslip.io}
resolved=$(python3 -I -c 'import socket,sys; print(" ".join(sorted({a[4][0] for a in socket.getaddrinfo(sys.argv[1], 443, socket.AF_INET)})))' "$HOST" 2>/dev/null)
[ "$resolved" = "$IP" ] || { bad "$HOST must resolve to $IP only (got '$resolved')"; exit 1; }
denied=$(python3 -I -c 'import socket,sys; print(" ".join(sorted({a[4][0] for a in socket.getaddrinfo(sys.argv[1], 443, socket.AF_INET)})))' "$DENIED" 2>/dev/null)
[ "$denied" = 169.254.169.254 ] || { bad "$DENIED must resolve to 169.254.169.254 (got '$denied')"; exit 1; }
security verify-cert -c "$TLS/leaf.pem" -p ssl -s "$HOST" >/dev/null 2>&1 ||
  { bad "this Mac does not trust the stand-in's certificate for $HOST (see --make-tls)"; exit 1; }
ok "setup: $HOST resolves to the private address $IP, $DENIED to 169.254.169.254, the certificate is trusted"

export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH
eval "$(bash "$NATIVE/scripts/ghostty-env.sh")" >/dev/null 2>&1
BUILD=$NATIVE/target/private-egress
LOG=$BUILD.log
if ! cargo build --locked -p muyad --features test-hooks --bin muyad --target-dir "$BUILD" >"$LOG" 2>&1 ||
   ! cargo build --locked -p muya-ptyd --target-dir "$BUILD" >>"$LOG" 2>&1 ||
   ! cargo build --locked -p muya-mcp --bin muya-ssh-mcp --target-dir "$BUILD" >>"$LOG" 2>&1; then
  bad "building the debug daemons and sidecar failed"; tail -20 "$LOG"; exit 1
fi
MUYAD=$BUILD/debug/muyad; PTYD=$BUILD/debug/muya-ptyd; SIDECAR=$BUILD/debug/muya-ssh-mcp

WORK=$(mktemp -d /tmp/muya-egress.XXXXXX); WORK=$(cd "$WORK" && pwd -P)
PIDS=()
cleanup() {
  for p in ${PIDS[@]+"${PIDS[@]}"}; do kill "$p" 2>/dev/null; done
  for p in ${PIDS[@]+"${PIDS[@]}"}; do wait "$p" 2>/dev/null; done
  rm -rf "$WORK"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

HOME_DIR=$WORK/home; mkdir -p "$HOME_DIR/.claude" "$WORK/bin"
# The broker asks `claude agents --json` who the caller is; the verifier writes its own pid while it plays an agent.
cat > "$WORK/bin/claude" <<'CLI'
#!/bin/sh
if [ "$1" = agents ] && [ -f "$HOME/agent-pid" ]; then
  printf '[{"sessionId":"sess-egress-verify","pid":%s,"kind":"interactive","cwd":"/tmp","status":"idle"}]\n' "$(cat "$HOME/agent-pid")"
elif [ "$1" = agents ]; then
  echo "[]"
else
  exit 1
fi
CLI
printf '#!/bin/sh\necho "[]"\n' > "$WORK/bin/opencode"
printf '#!/bin/sh\necho "muya-gateway-path=/usr/bin:/bin:/usr/sbin:/sbin"\n' > "$WORK/bin/login-shell"
chmod +x "$WORK/bin/claude" "$WORK/bin/opencode" "$WORK/bin/login-shell"

env HOME="$HOME_DIR" TMPDIR="$WORK" MUYA_PTYD_EXIT_WITH_PARENT=1 "$PTYD" --socket "$WORK/p.sock" >"$WORK/ptyd.log" 2>&1 &
PIDS+=($!)
for _ in $(seq 100); do [ -S "$WORK/p.sock" ] && break; sleep 0.1; done
env HOME="$HOME_DIR" PATH="$WORK/bin:/usr/bin:/bin:/usr/sbin:/sbin" TMPDIR="$WORK" SHELL="$WORK/bin/login-shell" \
  XDG_CONFIG_HOME="$HOME_DIR/.config" XDG_DATA_HOME="$HOME_DIR/.local/share" CODEX_HOME="$HOME_DIR/.codex" \
  MUYA_SSH_BROKER_SOCK="$WORK/b.sock" MUYA_TEST_GATEWAY_RELAY="$SIDECAR" \
  "$MUYAD" --socket "$WORK/m.sock" --ptyd "$WORK/p.sock" --broker --state-dir "$WORK" >"$WORK/muyad.log" 2>&1 &
PIDS+=($!); DAEMON=$!
for _ in $(seq 150); do [ -S "$WORK/b.sock" ] && break; sleep 0.1; done
[ -S "$WORK/b.sock" ] || { bad "the throwaway broker never bound its socket"; sed -n 1,10p "$WORK/muyad.log"; exit 1; }

python3 -I "$HERE/verify-mcp-private-egress.py" "$SIDECAR" "$HOME_DIR" "$WORK/b.sock" "$WORK/m.sock" \
  "$IP" "$HOST" "$DENIED" "$TLS" || fails=$((fails + 1))
kill -0 "$DAEMON" 2>/dev/null || bad "the throwaway muyad died during the run"

echo "verify-mcp-private-egress: $fails failure(s)"
[ "$fails" = 0 ]

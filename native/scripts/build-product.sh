#!/usr/bin/env bash
# Build the selected implementation of a product binary.
set -euo pipefail
NATIVE=$(cd "$(dirname "$0")/.." && pwd)
part=$1; shift
if [ -f "$NATIVE/labs/Cargo.toml" ]; then
  exec bash "$NATIVE/labs/scripts/build-part.sh" "$part" "$@"
fi
case "$part" in
  daemon) package=muyad; bin=muyad ;;
  sidecar) package=muya-mcp; bin=muya-ssh-mcp ;;
  *) echo "build-product: unknown part $part" >&2; exit 2 ;;
esac
exec cargo build --locked --manifest-path "$NATIVE/Cargo.toml" -p "$package" --bin "$bin" "$@"

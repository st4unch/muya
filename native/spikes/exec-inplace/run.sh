#!/usr/bin/env bash
# Builds and runs both in-place exec spikes in a throwaway directory.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
cc -O2 -Wall -o "$out/execve-pty" "$here/execve-pty.c"
cc -O2 -Wall -o "$out/setexec-inherit" "$here/setexec-inherit.c"
echo "== execve-pty"; "$out/execve-pty"
for n in 0 6; do echo "== setexec-inherit $n"; "$out/setexec-inherit" "$n"; done

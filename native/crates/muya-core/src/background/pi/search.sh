#!/bin/sh
# Pi's grep and find start `rg` and `fd` by name. This stands in front of both and starts the real one in the agent's sandbox.
PATH=${PATH#"${0%/*}:"}
export PATH
exec /usr/bin/sandbox-exec -p "$MUYA_SANDBOX" "${0##*/}" "$@"

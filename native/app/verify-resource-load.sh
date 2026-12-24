#!/usr/bin/env bash
# muya-verify: gui
# Debug app + actual CLIs. OpenCode uses its default free model with synthetic
# data only. Claude and Codex use a loopback model fixture. No account needed.
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d /tmp/muya-load.XXXXXX)
export TMPDIR="$work"
isolated_path="$HOME/.local/bin:$PATH"
cleanup() {
    # Codex may leave a background app-server after the dev terminal closes.
    if [[ -n ${DEV:-} && "$DEV" == "$(cd "$work" && pwd -P)"/muya-dev.* ]]; then
        while read -r pid exe; do
            case "$exe" in
                "$DEV"/home/.codex/packages/app-server-daemon/*/bin/codex)
                    kill "$pid" 2>/dev/null || true ;;
            esac
        done < <(ps -axo pid=,comm=)
    fi
    env -i PATH="$isolated_path" TMPDIR="$work" app/run-dev.sh stop
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
isolated() {
    env -i HOME="$1" PATH="$isolated_path" TMPDIR="$work" SHELL=/bin/zsh LANG=en_US.UTF-8 \
        OPENCODE_DISABLE_AUTOUPDATE=1 "${@:2}"
}
isolated "$work" MUYA_DEV_NO_APP=1 app/run-dev.sh start
. "$work/muya-native-dev.state"
isolated "$DEV/home" python3 -I app/verify-resource-load.py "$DEV" "$MUYAD_PID"

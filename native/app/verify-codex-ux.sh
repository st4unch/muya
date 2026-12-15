#!/usr/bin/env bash
# muya-verify: gui
# UX smoke test for Codex in New Agent: screenshots, accessible names, and visible text layout
# in both themes, followed by the real terminal/session/schedule interaction checks.
set -euo pipefail
cd "$(dirname "$0")"
MUYA_CODEX_UX=1 exec bash ./verify-codex.sh "$@"

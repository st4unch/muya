#!/usr/bin/env bash
# muya-verify: gui
# docs/prd-mcp-redesign.md: the MCP page as a whole on the REAL dev app, on the throwaway stack of verify-mcp-layout.sh.
#   AC16/17 Add Server: rows and JSON, problems at their field, a taken name, Review with the permission texts, a server added for real
#   AC18/19 Import: filters, Select all visible, names that cannot be chosen, Review with one consent each, move, Retry, a locked store
#   AC15 the Gateway draft against a change from elsewhere        AC20 every tab at 1024 to 2560 points, and 640 points high
#   AC21 Tab reaches the controls of every tab                    AC22 the security texts, word for word
# Pictures: mcp-redesign-*.png in native/app/screenshots, or where INV_SHOTS says; they are for looking at, not for committing. Stops only what it started.
MUYA_MCP_CHECKS=verify-mcp-redesign exec bash "$(dirname "${BASH_SOURCE[0]}")/verify-mcp-layout.sh"

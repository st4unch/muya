---
status: done
prd: docs/prd-mcp-toon-output.md
---

## Progress

- 2026-12-15 — Specified tool-result rendering and compatibility in the mini-PRD. Base is `c068d47d` on the gateway branch with the 5.0.18 ledger. The token research favors TOON for uniform rows and compact JSON for nested objects. No dependency is needed.
- The gateway verifier defaults to launching AppKit. Its headless verification must use an explicit no-GUI path. The secrets parity shell script uses AppKit, screenshots and the clipboard, so use the Rust headless parity suite.
- Implemented table and compact JSON output in the native sidecar using the existing `serde_json` dependency. Session tables keep the values previously shown in text, a one-based current-row marker, and the waiting-session instruction. They avoid repeating terminal kind and current-session booleans that remain in structured JSON. Search text carries the ranked ids, flags and 100-character previews. The full descriptions, top-three schemas and rank metadata remain in JSON.
- Kept the session transcript verbatim with a shorter heading. Encoding a transcript as JSON escaped newlines and embedded tool results, adding tokens in the test. Schedule definitions remain nested compact JSON, while schedule history contains a TOON table plus scalar run metadata.
- `MUYA_MCP_TEXT_FORMAT=json` restores the previous successful text byte for byte. Updated the old parity test to run in compatibility mode and changed schedule JSON assertions to consume `structuredContent`. The tool list remains byte-identical and the version suffix remains `tools-5b8be47f` in both output modes.

## Token measurements

`native/tests/measure-mcp-text.py` drove the standalone sidecars compiled from `c068d47d` and this branch over MCP stdio. The broker fixture supplies eight sessions (two terminal tabs, one waiting Claude session), a conversation containing a tool result, three usage windows, six SSH servers with optional PSMP profiles, three PSMP profiles, six vault entries, six operations, six schedules, five historical runs and typical single-schedule results. Search and describe use the actual built-in catalog.

Counts are for decoded `content[0].text` with tiktoken 0.13.0 `o200k_base`. The compact JSON column encodes the same table fields, with optional cells padded. JSON equality and key order in `structuredContent` were checked for every case, along with exact baseline output in compatibility mode.

| Tool | Before | Compact JSON | After | Text change |
|---|---:|---:|---:|---:|
| `list_sessions` | 245 | 329 | 238 | -2.9% |
| `read_session` | 104 | – | 100 | -3.8% |
| `usage` | 64 | – | 61 | -4.7% |
| `ssh_list_servers` | 396 | 262 | 155 | -60.9% |
| `ssh_list_psmp_profiles` | 79 | 50 | 41 | -48.1% |
| `list_secrets` | 238 | 143 | 107 | -55.0% |
| `list_operations` | 152 | 98 | 80 | -47.4% |
| `schedules_list` | 1393 | – | 911 | -34.6% |
| `schedule_history` | 475 | 328 | 257 | -45.9% |
| `schedule_create` | 149 | – | 100 | -32.9% |
| `schedule_update` | 149 | – | 100 | -32.9% |
| `schedule_set_enabled` | 21 | – | 15 | -28.6% |
| `schedule_run_now` | 34 | – | 28 | -17.6% |
| `schedule_delete` | 15 | – | 11 | -26.7% |
| `search_tools` | 189 | 205 | 176 | -6.9% |
| `describe_tool` | 101 | – | 98 | -3.0% |
| `run_tool` | 245 | 329 | 238 | -2.9% |

The 16 distinct direct-call examples fell from **3,804 to 2,478 tokens (−34.9%)**. The `run_tool` row measures the same `list_sessions` result through its gateway wrapper and is excluded from that total. The seven TOON payloads round-tripped through the reference `@toon-format/toon` 4.4.0 decoder with matching values after optional cells were padded. The reference decoder is a verification aid, with no new shipping dependency.

The first sample showed a longer text reply for `describe_tool`. The compact reply now emits the full description and leaves the id, schemas and other metadata in structured JSON. The caller already supplies the exact id. The golden tool list still matches across both text modes.

## Headless verification

| Check | Result |
|---|---|
| `MUYA_GW_HEADLESS=1 bash app/verify-mcp-gateway.sh` | 129 live checks passed. The compatibility mode matched all 42 keyword replies from the pre-change sidecar. Tested the default TOON vault list, downstream JSON schema, real terminal screen read, and gateway stdio, HTTP, OAuth, audit and client hooks. Both daemons were local debug builds. The earlier 5.0.16 search reference differs in 11 of 42 cases on this branch, so the text compatibility comparison uses `c068d47d`. |
| `bash app/verify-caller-binding.sh` | 2 passed under the real Claude Code executable, with its disposable registry, a model stub on loopback, and a throwaway broker. The caller was identified by ancestry and an invented claim did not replace that identity. |
| `cargo test --workspace --no-fail-fast` | 1,126 passed, 0 failed, 28 ignored across 71 test targets. Used the actual Cargo cache, a disposable HOME, and four Rust test threads. The final run passed the existing terminal reattach test after one earlier run missed its 600 ms output window. |
| `bash app/build.sh test` | 506 passed, 0 failed. |
| `bash native/tests/ac4-tools-list.sh` | 50,451 bytes matched the committed snapshot exactly. The standalone sidecar's version suffix was `tools-5b8be47f`. The release version files stay on the 5.0.18 base. |
| Rust vault parity | 4 passed, including opening a vault written by the historical Classic helper, HTTP and process redaction, and export/import. Ran the headless `muyad` `secrets_parity` test target as part of the workspace suite. The shell verifier requires the app, screenshots and clipboard. |

The gateway headless mode runs the broker flows with debug fixtures and leaves the UI and RSS checks out. It accepts the reference sidecar via `MUYA_GW_BASE_DIR` and the candidate via `MUYA_GW_SIDECAR`. The transcript and tool outputs above were produced in isolated homes and sockets. The installed Muya was outside all test stacks.

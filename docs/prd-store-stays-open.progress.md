---
status: active
prd: docs/prd-store-stays-open.md
started: 2026-12-31
---

## Changes (2026-12-31)
- Lock rule: `muyad/src/vault_idle.rs` asks macOS whether the screen is locked. Known unlocked: the store is in use. Unknown: the old rule.
- Control page: `App/StoreLock.swift`, `App/StatusStrip.swift`; the daemon says `muya://vault-unlocked`.
- Touch ID: `SSH/StoreEnclave.swift` makes and asks the key, `credstore/enclave.rs` seals the store's key for it
  (`~/.claude/muya-vault-touchid.json`, 0600). No Keychain, no provisioning profile.
- From the four-area test: folder requests for MCP servers, the start-up text, adding while the store is locked, direct gateway tools, crew
  reports by step, hook matcher and script, lab delete and lab send (private repository).

## Decisions
- The button is hidden where Touch ID is not set up: a button that can only fail helps nobody.
- A hook's command leaves Muya only as a program name or as the path of its recorded script (`discovery.rs`), also if a scanner made a mistake.

## Checks
- `native/app/verify-store-lock.sh`: strip and a real enclave key without the finger gate.
- NOT seen: the real Touch ID prompt. The Mac used has no reader.

## Security review (2026-12-31, a second agent that only read the code)
| Finding | Severity | Done |
|---|---|---|
| A public key written into the Touch ID file by another program would get the store's next key at a change of the master password | High | The file carries a mark made with the store's key; without it nothing is sealed and Touch ID goes off. Test with a swapped key |
| Keys pressed at the lock screen kept the store open | Low | The 15 minutes run from the lock |
| The refusal of a path told whether it exists in a protected folder | Low | One answer for both, also through links |
| A file named by a hook's argument was shown as its command | Low | Only what the hook runs is shown |

Checks after the fixes: muya-core, muyad, muya-mcp and Labs tests, 719 Swift tests, `verify-store-lock`, `verify-vault-change-password`,
`verify-vault-unlock`, `verify-secrets-parity`, `verify-mcp-pending-approval`, `verify-ssh` (its file list was out of date and is repaired).

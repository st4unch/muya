# Mini-PRD: the Password Store stays open while the Mac is open, and Touch ID works

## Intent (operator, 2026-12-31)
- The store locked while the operator used the Mac. It must not lock unless the Mac is locked, also not while Muya is in the background.
- When it is locked, the bottom of the Control page says "Password Store locked" with an Unlock button.
- "Touch ID is not available for this build of Muya (macOS refused Keychain access)" on a Mac that has Touch ID: make it work.

## Findings
- `muyad/src/vault_idle.rs` locked after 15 minutes without input anywhere. The operator's display sleeps after 180 minutes, so the store locked on an
  open Mac whenever agents worked and nobody typed.
- The Touch ID key was an item of the data-protection keychain (`credstore/keychain.rs`). macOS lets only a program with a keychain access group write
  there, and for a Developer ID program that needs a provisioning profile inside a bundle. `muyad` is a plain program without one: error -34018.
- A key of the Secure Enclave that stays outside the Keychain (CryptoKit) needs neither. Tried on 2026-12-31 with a hardened, ad-hoc signed program:
  create, store as bytes, open again and agree work; use without a person is refused (-1004).

## Decisions
| # | Decision | Why, and what was refused |
|---|---|---|
| D1 | Locks only when the Mac is locked AND nobody used it for 15 minutes (`IOConsoleLocked`); after a sleep of 15 minutes; or by Lock | Locking at once with the screen would stop agents more often than today. When the answer is not known or another user has the screen, the old rule counts |
| D2 | The strip that already shows progress and "Update ready" shows the lock | A banner of its own would be a second place at the bottom |
| D3 | Touch ID through a Secure Enclave key made by the app; `muyad` keeps the store's key sealed for it in `~/.claude/muya-vault-touchid.json` (0600) | A provisioning profile: needs the Apple account, a new bundle for `muyad` and renewal. The login keychain: any program signed by us reads it without a finger. `LAContext` alone: a yes/no that code can skip |
| D4 | Same gate as before: a finger that is enrolled now, or the Mac's password | Unchanged from prd-vault-touchid-autolock.md |
| D5 | Offered only where macOS says Touch ID is set up | On a Mac without a reader it would quietly be "open with the Mac's password", which nobody asked for |

## How Touch ID works
1. Turn on (store open): the app makes the enclave key and sends its bytes and public part (`vault.touchid.enable`). `muyad` makes a P-256 key for this one
   time, agrees with the public part, derives a key (HKDF-SHA256 over both public parts) and seals the store's key with AES-256-GCM.
2. Unlock: `vault.touchid.request` gives the enclave key's bytes and the one-time public part; the app asks the enclave to agree, which shows the prompt;
   `vault.unlock {biometric, ephemeral, shared}` opens the sealed key and with it the store.
3. A change of the master password seals the new key for the same enclave key, no prompt needed.
The bytes of the enclave key are useless on another Mac. Neither the store's key nor the master password reaches the app.

Risk: another program of this user can read the file and ask the enclave too; the person then sees a prompt that names that program. The Keychain item
would have been closed to it. Accepted: such a program could show a false password dialog as well, and nothing opens without the person.

## Protection list
Vault file format, master password unlock, change of the master password, `Lock`, agents get no unlock (`vault.touchid.request` is for the operator's app only).

## Acceptance
- AC1 Unlocked Mac, 200 minutes without input: the store stays open. Locked Mac, 15 minutes: it locks. Not known: old rule.
- AC2 Locked store: the strip shows the text and Unlock on the Control page; Unlock opens the sheet; after unlocking it goes, also when unlocked elsewhere.
- AC3 A sealed key opens only with the enclave's agreement; a wrong one, or one for an older seal, opens nothing.
- AC4 In the real app with a real enclave key: turn on, lock, unlock; change the master password, lock, unlock; turn off removes the file.
- AC5 An agent's connection is refused `vault.touchid.request`.
- AC6 (operator, on a Mac with Touch ID, signed build) The fingerprint prompt appears and opens the store.

## Longevity
The file has a version; an unknown one means "turn Touch ID on again". Nothing else depends on it: deleting it loses only the shortcut.

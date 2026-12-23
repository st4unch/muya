# Notes Vault Sync Implementation Plan — P3 (Swift UI)

> **For agentic workers:** implement task by task; steps use checkbox (`- [ ]`) syntax. One writer per file.
> Research before code, no code the task does not need. Test first: see the test fail before the fix.

**Goal:** The operator switches notes vault sync on, picks mode and network, adds a paired Mac to the group,
sees status and conflicts, confirms a mass delete and presses "Sync now", all from Muya's Settings. No backup
(P4).

**Architecture:** One new feature folder `native/app/Sources/NotesSync/`. `NotesSyncLogic.swift` holds the
decoding types, the text rules and a `@MainActor` service over the existing `SSHRpc` seam; it has no AppKit
and is compiled into the unit tests. `NotesSyncPanel.swift` is a sheet over the Settings window, built like
`VaultConfigPanel`, opened from a second row in Settings › Notes. The daemon is not changed: every call is an
existing `notes_sync.*` RPC, and the panel refreshes on the existing `notes-sync-changed` event.

**Tech Stack:** Swift, programmatic AppKit, the app's own kit (`ModalLayout`, `Themed*`, `Dialogs`, `Toasts`);
the home-made test runner in `native/app/Tests`; `bash` verify script over the debug socket.

**Spec:** `docs/prd-vault-sync.md` (§6.3, §6.5, §6.7, §6.8) · record: `docs/prd-vault-sync.progress.md` ·
P2 plan: `docs/prd-vault-sync.plan-p2.md` (RPC behaviour).

## Global Constraints

- Build environment for every shell, from `native/`: `export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH;
  eval "$(bash scripts/ghostty-env.sh)"`. The app builds with `-warnings-as-errors`.
- Never touch the operator's running Muya or real data: no `pkill`, every run under `run-dev.sh`'s throwaway
  `HOME`. No absolute home paths or private information in anything committed. No push.
- UI text in English. Colours only through `Theme.dynamic(.token)`. Rows are built with
  `ModalLayout.settingRow` / `ModalLayout.rowsBox`; no `NSAlert`, use `Dialogs.shared.confirm` and `Toasts`.
- No Codable: decode `Any` with hand-written `init?(json:)`, as `BridgePeer` and `VaultLogic` do.
- Callbacks on the main actor, no async/await. Comments ≤ 2 lines and only *why*.
- Files outside `Sources/App` are not globbed: `NotesSyncLogic.swift` goes into `CLIENT=(…)` in
  `app/build.sh`, the panel and debug files into the app compile line.
- The app never sends `vault_path` to `notes_sync.set_config` (the daemon refuses it); the path stays with
  the existing Notes vault panel.
- A surface is done only when `verify-vault-sync.sh` passes and dark and light screenshots were looked at.

## Decisions fixed here (not in the spec)

| # | Decision | Reason |
|---|---|---|
| P3-1 | A separate sheet "Notes vault sync" opened from Settings › Notes, not rows added inside `VaultConfigPanel` | That panel is a path picker with its own apply/restart flow; sync has ten controls and a live list |
| P3-2 | Every control applies at once through `set_config` / `set_device`, then reloads `status` | Same as `PairedMacsSection`; the daemon validates, so the UI shows its error and the reloaded truth |
| P3-3 | The On switch is disabled until a network is chosen; the network control starts with nothing selected | The daemon refuses to enable without a network; no default, because "Any network" publishes the device id |
| P3-4 | The device list comes from `notes_sync.devices` only; pairing stays where it is (no Swift pairing UI exists today) | Pairing UI is a separate feature. An empty list says where to pair |
| P3-5 | Each device row has an address field (`host:port`, comma separated) and the panel shows this Mac's `local_addrs` with a Copy button | "Local network only" with discovery off needs a typed address; this is the only way to enter one |
| P3-6 | Refresh is event-driven (`notes-sync-changed`, coalesced 0.2 s) plus one reload when the panel opens and when the app becomes active. No polling timer | The host already emits the event on every state change |
| P3-7 | `notes_sync.app_active` is sent on `applicationDidBecomeActive`, at most once per 20 s, always (the daemon ignores it when sync is off) | §6.3 "Muya comes to the front" claims active; throttle copied from `VaultIdleBridge` |
| P3-8 | A pending mass delete shows in the device row with a "Review…" button; the dialog states the count and sends that count | `confirm_deletes` is bound to the count the operator saw |

## Review Focus

1. Status arrives while a text field is being edited: the reload must not overwrite the field with focus.
2. The daemon refuses a change (bad address, bad label, sync off): the control snaps back to the reloaded
   value and the daemon's sentence is shown, not swallowed.
3. An unknown `state`, `connection` or `mode` value from a newer daemon: shown as plain text, never a crash
   or an empty panel.
4. The mass-delete count changes between showing the dialog and confirming: the daemon's refusal is shown and
   the row reloads with the new count.
5. Disconnected from `muyad` (`.notConnected`): the panel says so and disables its controls instead of
   showing stale values as current.

Each has a named test below (Tasks 1, 2, 4).

---

### Task 1: Types and text rules

**Files:** Create `native/app/Sources/NotesSync/NotesSyncLogic.swift` · Create
`native/app/Tests/NotesSyncTests.swift` · Modify `native/app/build.sh` (`CLIENT`) ·
Modify `native/app/Tests/main.swift` (add `runNotesSyncTests()`).

**Produces:**

```swift
enum NotesSyncMethod { static let status = "notes_sync.status" /* … one per RPC */ }
enum SyncMode: Equatable { case realtime, interval(Int), manual, other(String)
  init(json: Any?); var json: Any; static let choices: [SyncMode]   // realtime, 5, 10, 25, 60, manual
  var title: String }                                              // "Realtime", "Every 5 min", "Manual"
enum SyncNetwork: String { case any = "Any", local = "Local" }
enum SyncState: Equatable { case off, noVault, idle, syncing, error(String), other(String) }
enum SyncConnection: Equatable { case offline, direct, relayed, refused(String), other(String) }
struct SyncReport: Equatable { var taken, deleted, merged, conflicts, failed: Int; var atMs: Int }
struct SyncDevice: Equatable { var spkiHash, label: String; var inGroup: Bool; var connection: SyncConnection
  var needsDeleteConfirm: Int?; var lastReport: SyncReport?; var lastError: String?; init?(json: Any) }
struct SyncStatus: Equatable { var enabled: Bool; var mode: SyncMode; var network: SyncNetwork?
  var lanDiscovery, lanDiscoveryRunning: Bool; var deviceLabel: String; var state: SyncState
  var active: String?; var thisIsActive, claimConfirmed: Bool; var lastSyncMs: Int?
  var devices: [SyncDevice]; var conflicts: [String]; var localAddrs: [String]; var vaultPath: String?
  init?(json: Any) }
enum NotesSyncText {
  static func statusLine(_ s: SyncStatus, nowMs: Int) -> String
  static func deviceLine(_ d: SyncDevice) -> String
  static func parseAddrs(_ field: String) -> [String]      // split on comma/whitespace, drop empties
  static func ago(_ ms: Int, nowMs: Int) -> String }        // "just now", "2 min ago", "3 h ago", "5 d ago"
```

JSON keys are the daemon's snake_case names (`spki_hash`, `in_group`, `needs_delete_confirm`, `last_report`,
`at_ms`, `lan_discovery_running`, `this_is_active`, `claim_confirmed`, `last_sync_ms`, `local_addrs`,
`vault_path`); `mode` is `"Realtime"`, `{"Interval": n}` or `"Manual"`; `state` and `connection` are a string
or a one-key object (`{"Error": msg}`, `{"Refused": why}`).

`statusLine` rules, first match wins:

| Condition | Text |
|---|---|
| `.off` | `Off` |
| `.noVault` | `No notes vault set` |
| `.error(m)` | `Error: <m>` |
| `.syncing` | `Syncing…` |
| `.idle`, `thisIsActive`, `!claimConfirmed` | `Active: this Mac (not confirmed, no device reachable) · <ago>` |
| `.idle`, `thisIsActive` | `Up to date · active: this Mac · <ago>` |
| `.idle`, other active | `Up to date · active: <active> · <ago>` |
| `.other(t)` | `<t>` |

`<ago>` is `never synced` when `lastSyncMs` is nil. `deviceLine`: `connected (direct)`, `connected (relayed)`,
`offline`, `refused: <why>`; when `lastError` is set and the device is offline, `offline · <lastError>`.

- [ ] **Step 1:** Write `runNotesSyncTests()` with tests `status_decodes_every_field`,
  `mode_round_trips` (each of `choices` → `json` → `init(json:)` equal), `device_decodes_refused_and_report`,
  `status_line_table` (one check per row above), `ago_buckets` (0 s, 119 s → `1 min ago`, 2 h, 3 d),
  `parse_addrs` (`"10.0.0.2:7000, 10.0.0.3:7000\n"` → two; `"  "` → none), and Review Focus 3:
  `unknown_enum_values_survive` (`state: "Paused"`, `connection: {"Queued": 1}`, `mode: "Hourly"` decode to
  `.other` and `statusLine` returns `Paused`).
- [ ] **Step 2:** `bash app/build.sh test` → fails to compile (types missing).
- [ ] **Step 3:** Implement the file; add it to `CLIENT` and the runner list.
- [ ] **Step 4:** `bash app/build.sh test` → all green, the new tests listed.
- [ ] **Step 5:** Commit.

### Task 2: Service

**Files:** Modify `NotesSyncLogic.swift`, `Tests/NotesSyncTests.swift`.

**Consumes:** `SSHRpc`, `RpcFailure` (`Sources/SSH/SSHService.swift:8-13`).

**Produces:**

```swift
@MainActor final class NotesSyncService {
  init(rpc: SSHRpc)
  func status(_ done: @escaping @MainActor (Result<SyncStatus, RpcFailure>) -> Void)
  func setConfig(_ change: [String: Any], _ done: @escaping @MainActor (RpcFailure?) -> Void)
  func setDevice(spkiHash: String, sync: Bool, addrs: [String]?, _ done: @escaping @MainActor (RpcFailure?) -> Void)
  func syncNow(_ done: @escaping @MainActor (RpcFailure?) -> Void)
  func confirmDeletes(spkiHash: String, count: Int, _ done: @escaping @MainActor (RpcFailure?) -> Void)
  func appActive()                                   // fire and forget
}
```

`status` uses `notes_sync.status` alone (it already carries `devices` and `conflicts`); `.devices` and
`.conflicts` are not called. `setDevice` omits `addrs` from the params when it is nil, so a toggle does not
wipe typed addresses. A reply that does not decode is `RpcFailure(message: "unexpected reply from muyad")`.

- [ ] **Step 1:** Tests with a fake like `FakeVaultRpc` (`Tests/P12Tests.swift`):
  `set_device_toggle_sends_no_addrs`, `set_device_with_addrs_sends_them`,
  `confirm_deletes_sends_the_shown_count`, `set_config_sends_only_the_change`,
  `status_passes_the_daemon_error_through` (Review Focus 2 and 5: the fake answers
  `RpcFailure("not connected")`; the result is that failure, unchanged), `bad_reply_is_an_error`.
- [ ] **Step 2:** Run → red. **Step 3:** Implement. **Step 4:** Run → green. **Step 5:** Commit.

### Task 3: Panel, settings row, mock data

**Files:** Create `native/app/Sources/NotesSync/NotesSyncPanel.swift` · Modify
`native/app/Sources/App/SettingsPalette.swift` (Notes section, next to `showVault()` at `:132-137`, `:526`) ·
Modify `native/app/Sources/App/Mock.swift` · Modify `app/build.sh` (app compile line).

**Consumes:** `NotesSyncService`, `NotesSyncText`; `VaultConfigPanel` (`Sources/Vault/VaultPanel.swift:51`)
as the model for the sheet (`EscWindow`, `init(rpc: SSHRpc, parent: NSWindow)`).

**Produces:** `final class NotesSyncPanel { init(rpc: SSHRpc, parent: NSWindow); func show(); func reload();
var snapshot: String }` and `SettingsController.showNotesSync()`. `snapshot` is a plain-text dump of what the
panel shows (one `key: value` line per control and per device row), for Task 5's debug command.

Layout, top to bottom, each a `settingRow` inside one `rowsBox` unless noted:

| Row | Control | Helper |
|---|---|---|
| Sync notes vault | `ThemedSwitch` | status line (`NotesSyncText.statusLine`); `Choose a network first` while none is chosen |
| Network | `ThemedSegmented` `Any network` / `Local network only`, none selected at first | Any: `Works across networks. Your device id and relay address are published to the iroh project's discovery service; a relay can see IP addresses, timing and volume, never note content.` Local: `Direct connections only. No relay, no discovery service.` |
| Find devices on this network | `ThemedSwitch`, enabled only for Local | `Announces this Mac's sync key and local addresses on every network it joins, including public Wi-Fi.` plus ` Not running: discovery could not start.` when configured on and `lanDiscoveryRunning` is false |
| Mode | `ThemedSelect` over `SyncMode.choices` | `A full rescan also runs on connect and every 30 minutes.` |
| This Mac's name | text field, applies on Return / focus loss | `Shown on your other Macs.` |
| This Mac's addresses | mono label of `localAddrs`, `Copy` button | `Type one of these on the other Mac when discovery is off.` |
| Devices (second `rowsBox`) | Task 4 | |
| Conflicts | `Show` button, hidden when none | `<n> files kept as copies` |
| footer | `Sync now` (primary), `Done` | error line in `.dangerText` |

`reload()` calls `status`, then fills every control except the one that holds keyboard focus (Review Focus 1).
On failure it shows the message in the footer and disables every control but `Done` (Review Focus 5). Each
control's change handler calls `setConfig` with one key, shows a failure in the footer, and reloads either
way (P3-2). `Show` lists the conflict paths in the same sheet (a scrolling mono list with a `Back` button);
no file is opened or modified from here.

- [ ] **Step 1:** Mock first: `MockData.call` answers `notes_sync.status` with an enabled, Local,
  two-device status (one `Direct`, one `Offline` with `needs_delete_confirm: 12`, two conflicts) and `null`
  for the writes.
- [ ] **Step 2:** Build the panel and the Settings row `Notes vault sync…`.
- [ ] **Step 3:** `bash app/build.sh` → builds with no warnings.
- [ ] **Step 4:** Launch in mock mode under a throwaway `HOME`, open the panel, take dark and light
  screenshots, and compare spacing and type with the Paired Macs section. Record the screenshots' paths in
  the progress file.
- [ ] **Step 5:** Commit.

### Task 4: Device rows and the mass-delete confirmation

**Files:** Modify `NotesSyncPanel.swift`, `NotesSyncLogic.swift`, `Tests/NotesSyncTests.swift`.

**Consumes:** `Dialogs.shared.confirm(over:title:message:confirmTitle:danger:onConfirm:)`
(`Sources/App/Dialogs.swift:102`); the row shape of `PairedMacsSection` (`Sources/App/PairedMacsSection.swift`).

**Produces:** `NotesSyncText.deleteConfirm(_ d: SyncDevice) -> (title: String, message: String)?` (nil when
nothing is pending).

Per device row: label (fixed 160 pt) and `deviceLine`, an address field (placeholder `host:port`), a
`Sync` `ThemedSwitch` bound to `inGroup`, and, only when `needsDeleteConfirm` is set, a warning line
`Waiting: <n> deletions need your review` with a `Review…` button. Empty list: helper
`No paired Macs. Pair one first, then switch it on here and on the other Mac.` The toggle calls `setDevice`
with `addrs: nil`; the address field calls it with the parsed list and the row's current `inGroup`.

Dialog: title `Delete <n> files from this Mac?`, message `<label> deleted <n> files. Syncing will delete
them here too. Each one is kept in the version history first.`, confirm title `Delete <n> files`,
`danger: true`. Confirm sends `confirmDeletes(spkiHash:, count: n)` with the `n` in the dialog, then reloads.

- [ ] **Step 1:** Tests `delete_confirm_states_the_count`, `no_pending_delete_no_dialog`, and Review Focus 4
  `a_stale_count_shows_the_daemon_refusal` (fake answers `confirm_deletes` with
  `RpcFailure("nothing to confirm for this device")`; the service returns it unchanged).
- [ ] **Step 2:** Red. **Step 3:** Implement text, rows and dialog. **Step 4:** Green; mock-mode screenshots
  of the row with a pending delete and of the dialog, dark and light. **Step 5:** Commit.

### Task 5: App wiring and debug commands

**Files:** Modify `native/app/Sources/App/main.swift` (`applicationDidBecomeActive`, `:131`) · Create
`native/app/Sources/NotesSync/DebugNotesSync.swift` (`#if MUYA_TEST_HOOKS`) · Modify
`native/app/Sources/App/Debug.swift` (command chain, `:432`) · Modify `NotesSyncLogic.swift`,
`Tests/NotesSyncTests.swift`, `app/build.sh`.

**Produces:**

```swift
struct Throttle { init(seconds: Double); mutating func allow(now: Double) -> Bool }   // in NotesSyncLogic
extension DebugServer { func runNotesSync(_ cmd: String, _ arg: String) -> String? }
```

Debug commands: `notes-sync-open`, `notes-sync-close`, `notes-sync-snap` (returns `panel.snapshot`),
`notes-sync-set <key> <value>` (`enabled`, `network`, `lan_discovery`, `mode`, `device_label`; drives the same
handler as the control), `notes-sync-device <spki_hash> sync|addrs <value>`, `notes-sync-review <spki_hash>`
(opens the dialog; the existing `dialog press` confirms it), `notes-sync-now`.

The panel subscribes to `Store.eventNotification` and reloads on name `notes-sync-changed`, coalesced 0.2 s
(P3-6), and unsubscribes when it closes. The app delegate calls `service.appActive()` through a
`Throttle(seconds: 20)` (P3-7).

- [ ] **Step 1:** Test `throttle_allows_once_per_window` (0 → true, 5 → false, 20 → true). Red.
- [ ] **Step 2:** Implement `Throttle`, the delegate call, the subscription and the debug file. Green.
- [ ] **Step 3:** `bash app/build.sh` and `bash app/build.sh test` green. Commit.

### Task 6: `verify-vault-sync.sh` (two stacks at once)

**Files:** Create `native/app/verify-vault-sync.sh`. Model: `native/app/verify-p12.sh`.

No existing script runs two stacks together. `run-dev.sh` keeps its state in `$TMPDIR/muya-native-dev.state`,
so each stack gets its own `TMPDIR` (`A` and `B`) and the script sources each state file into `DEV_A` /
`DEV_B`. Both are stopped in one `EXIT` trap, by the pids in their state files only. Each `HOME` gets a notes
vault folder with `.obsidian/` and `muya-vault-config.json` pointing at it, written before the daemons start.

Pair the stacks over each app's `rpc-json` debug command with the sequence `pair()` uses in
`native/crates/muyad/tests/vault_sync.rs:402-420` (`bridge.remote_listen`, `pair_invite`,
`pair_start_listener`, `pair_connect`, `pair_confirm_sas` on both), on loopback.

Assertions, in order (each `wait_for` on `notes-sync-snap` or on the file system):

| # | Drive | Expect |
|---|---|---|
| 1 | open the panel on A, nothing set | `enabled: off`, switch disabled, helper `Choose a network first` |
| 2 | A and B: `network Local`, `enabled on` | status line leaves `Off`; `local_addrs` not empty |
| 3 | A and B: `device <peer> sync on`, B's address typed on A | A's row `connected (direct)`; B's row the same |
| 4 | write `note.md` in A's vault | the file appears in B's vault with the same bytes within 10 s (AC2) |
| 5 | `app-activate` on B, then edit on B | B's status `active: this Mac`; A's names B (AC11) |
| 6 | `mode Manual` on both, write on A, wait 6 s | absent on B; after `notes-sync-now` on A it appears (AC3) |
| 7 | disconnect (B `enabled off`), edit the same line on both, B `enabled on` | conflicts row `1 files kept as copies` on one side (AC5) |
| 8 | stop B's sync, delete enough files on A to pass the mass-delete limit, restart | B's row shows `Waiting: <n> deletions`; files still on B; `notes-sync-review` + `dialog press` → files gone on B, each in the version history (AC7) |
| 9 | A: `device <peer> sync off` | B's row for A stops being connected; a new file on A does not reach B (AC8) |
| 10 | A: `enabled off` | status `Off`; a new file on A's vault is not transferred (AC1) |
| 11 | dark and light `screencapture -l` of the panel on A | files written; looked at by the implementer |

Negative control (GR-2), recorded in the progress file: with the `confirmDeletes` call removed from the
dialog's confirm handler, row 8 must fail; with the event subscription removed, row 3 must time out.

- [ ] **Step 1:** Write the script. **Step 2:** Run it; fix what it finds in Tasks 1–5 (each fix test-first).
- [ ] **Step 3:** Run it three times in a row, all green; run both negative controls, both red; restore.
- [ ] **Step 4:** `ps` and `ls "$TMPDIR"` show no leftover dev process or directory. Commit.

### Task 7: Record and hand-over

**Files:** Modify `docs/prd-vault-sync.progress.md`, `docs/prd-vault-sync.md` (§6.7: sheet instead of rows in
the Vault Source panel, the `app_active` and `confirm_deletes` RPCs, no backup rows yet), `tasks/todo.md`.

- [ ] **Step 1:** Progress entry: commands run with their numbers, screenshots, negative controls, what was
  not verified.
- [ ] **Step 2:** Rewrite the P2 Task 11 real-hardware checklist rows as panel steps (which control, what to
  read), so the operator can run it on two Macs. Mark AC15's `verify-vault-sync.sh` half; tick P3.
- [ ] **Step 3:** Independent review of the whole P3 diff; security checklist (org rule 6); commit.

## Not in P3

Backup rows (P4). Pairing UI. Editing or resolving conflicts in the app. `retention_days` (the daemon default
stays; a control comes with the backup settings in P4, which share it). A menu-bar or main-window sync
indicator. Any daemon change: if a task needs one, stop and return to the operator.

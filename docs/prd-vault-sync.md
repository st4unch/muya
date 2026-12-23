# PRD: Notes vault sync between the operator's Macs, with scheduled backup

- Date: 2026-12-19
- Type: PRD (design; nothing is built until the operator approves this document)
- Record: `docs/prd-vault-sync.progress.md`
- Applies to: Muya 5 (`native/`). Classic is not touched.

## 1. Problem

The operator uses Muya on two portable Macs. Each has its own copy of the Obsidian notes vault (the folder
set in Settings → Notes vault, stored as `vault_path` in `~/.claude/muya-vault-config.json`). The copies
drift. The operator wants Muya to keep them the same: a change on one Mac reaches the other right away or
on a chosen interval, wherever the two Macs are, and the vault is also copied to an external disk or folder
on a schedule.

"Vault" here always means the **notes vault** (`notes_vault.*` RPCs). The encrypted credential vault
(`vault.*`, `credstore.rs`) is not part of this feature and is never synced.

## 2. What exists today

| Piece | State |
|---|---|
| Vault path | One place, validated (a folder containing `.obsidian/`): `muya-core/src/vault.rs` |
| Muya and the notes | Muya never reads or writes notes. It only starts a search server over the Smart Connections plugin's `.smart-env/` data. There is no graph or link code in Muya |
| Bridge (`bridge_remote.rs`) | Pairing (8-digit PIN, SPAKE2, SAS) and a pinned-peer registry exist. The data channel is unfit for files: remote `File`/`Task` kinds are refused, 4 KB agent messages (`bridge_mcp.rs`), one TCP connection per message, dial by a hand-typed IP, no NAT traversal |
| File watching | `notify` 8.2 in `muya-core/src/watcher.rs` (FSEvents, debounced) |
| Periodic work | `muyad --scheduler` (`scheduler_host`), 15 s tick; today it only runs `claude -p` jobs |
| Settings | `SettingsSchema.rows` (Swift) + `AppPrefs` in `app_prefs.rs` via `prefs.get` / `prefs.set` |

## 3. Goals, non-goals, anti-goals

**Goals**
- G1. Two-way sync of notes and attachments between the Macs of one operator (a *device group*).
- G2. Works on the same LAN and across different networks, with no server of the operator's own.
- G3. Modes: realtime, every 5 / 10 / 25 / 60 minutes, or manual ("Sync now").
- G4. One *active device* at a time: a device takes the other side's changes before it starts writing, and
  tells the group it is now the active one. This is a signal and an ordering rule, not a lock: Muya cannot
  stop Obsidian from writing on the passive Mac, it warns (§6.3).
- G5. Scheduled one-way backup to one or more folders (external disk included).
- G6. Nothing is ever lost silently: every overwritten or deleted file is kept in a version history first.

**Non-goals (this PRD)**
- Sync while one Mac is asleep or off (needs a store-and-forward server; see §11).
- Pairing two Macs that are on different networks. The first pairing uses the existing bridge pairing, which
  dials an address directly, so the two Macs pair once on the same network; after that sync works anywhere.
- A relay server of our own (§11).
- Syncing `.obsidian/` settings and plugins — designed as an off-by-default switch, built later if asked.
- A standard vault skeleton/template for new users.
- Real-time co-editing of one note (CRDT). More than one writer at a time is the exception, not the model.
- Sharing a vault between different people.

**Anti-goals** (would make the feature a failure even if it "works")
- A file replaced or deleted with no recoverable copy.
- A peer being able to write outside the vault folder.
- Vault contents readable by any third party in transit.
- Muya writing into the vault when sync is off.

## 4. Approaches considered

| Approach | Verdict |
|---|---|
| File-level state sync (manifest + content hash, Syncthing/Unison style) | **Chosen for the engine.** Fits one operator and few devices; smallest code; offline changes reconcile naturally |
| CRDT (Automerge / Yjs / Loro) | Rejected: notes are written by Obsidian and agents as plain files, so every change would need a file↔CRDT round trip; large added state |
| Git under the hood | Rejected: needs a remote, leaves conflict markers in notes, stalls on unresolved merges |
| rsync / rclone bisync | Rejected: external binaries, fragile delete inference, no text merge |

Transport, chosen by the operator on 2026-12-19:

| Transport | Verdict |
|---|---|
| Direct only (existing bridge dial) | Rejected as the only path: fails across networks |
| Own relay with a mailbox | Deferred: the operator has no server yet (§11) |
| `iroh` (QUIC, NAT hole punching, relay fallback) | **Chosen.** No server needed; stable 1.x API; content is end-to-end encrypted |

The engine does not know which transport carries it (§6.2), so adding the own relay later does not change it.

## 5. Decisions

| # | Decision | Reason |
|---|---|---|
| D1 | Engine lives in `muya-core` as a new module, pure logic over a `SyncTransport` trait; hosted by `muyad` | Testable without a network; transport can change |
| D2 | Pairing reuses the existing bridge pairing (PIN + SAS). A paired peer is added to the device group by an explicit switch on **both** Macs | No second trust ceremony; pairing alone must not expose the vault |
| D3 | Transport is `iroh` 1.7 with `default-features = false, features = ["tls-ring"]`; core crate only (no `iroh-blobs`/`-docs`/`-gossip`) | We only need an encrypted two-way stream to a known peer |
| D4 | Only group members are accepted: the peer's iroh id is checked against the group at handshake (`EndpointHooks::after_handshake`), before any application data | Allow-list at the earliest point |
| D5 | Manifest and per-peer base state are JSON files written atomically (tmp + rename); hash is SHA-256 (`sha2`, already a dependency) | No new storage or hash dependency for a few thousand files |
| D6 | Conflict detection is per peer pair against the last agreed state (*base*), not wall-clock time | Clock skew cannot lose data |
| D7 | `.md` conflicts: three-way merge (`diffy`) against the base copy; if it does not merge cleanly, keep both — the other side's version is written as `<name> (conflict <device> <YYYYMMDD-HHMM>).md` | Never leave merge markers in a note; never drop a version |
| D8 | Non-Markdown conflicts: keep both, same naming | No safe merge exists |
| D9 | Edit beats delete: a file deleted on one side and changed on the other is kept | Safer default |
| D10 | All sync state lives outside the vault, in `~/.claude/muya-vault-sync/` | The vault stays a clean Obsidian folder |
| D11 | Network setting has two values: **Any network** (iroh default discovery and public relays) and **Local network only** (no relay, no public discovery) | The operator decides whether third-party infrastructure is used |
| D12 | Backup is a separate one-way job in the same host, not a "peer" | Different failure modes; a disk is not a device |
| D13 | The iroh identity is the bridge identity: the iroh secret key is built from the Ed25519 seed in `BridgeIdentity.key_der`, so a peer's iroh id is the public key in the certificate it already presented at pairing (designer's call) | No second key to exchange, store or revoke; both uses are TLS peer authentication. P0 confirms the key formats line up; if not, fall back to a separate key carried in a `serde(default)` field of the pairing messages |
| D14 | `PinnedPeer` gains two `#[serde(default)]` fields: the peer's public key and the group switch. A peer paired before this feature has no stored key; it is filled in from the certificate on the next bridge connection, after checking it against the pinned `spki_hash`, or by pairing again | The registry stores only a hash today (`bridge_remote.rs:292`); no schema-version bump |
| D15 | There is no silent network default: turning sync on for the first time makes the operator pick **Any network** or **Local network only** | Using third-party discovery and relays must be a choice |

New dependencies: `iroh`, `diffy`, `unicode-normalization`, `iroh-mdns-address-lookup` for local discovery, and `n0-future` (already in the lock through iroh) to filter looked-up addresses.
Each gets a licence and advisory check (`native/scripts/licence-check.sh`, RustSec) before it is added.
Not added: `rusqlite`, `blake3`, `ignore`, `fastcdc`, any CRDT crate.

## 6. Design

### 6.1 What is synced

| Path | Synced |
|---|---|
| Notes and attachments (every regular file not listed below) | Yes |
| `.obsidian/` | No (later: optional switch; `workspace*.json` never) |
| `.smart-env/`, `.trash/`, `.git/`, any file or folder whose name starts with a dot (incl. `.DS_Store`) | No |
| Symlinks | Never followed, never created |
| Files over the size limit (default 200 MB) | Skipped and listed in the status |

Path keys are relative, `/`-separated, Unicode NFC. Two paths that differ only by case or normalization are
a reported error; neither is written over the other.

### 6.2 Engine (`muya-core/src/vault_sync/`)

- **Scan**: walk the vault, apply §6.1, hash files whose size or mtime changed since the last scan.
- **Manifest**: `path → {hash, size, mtime}` for this device.
- **Base** (one per peer): the manifest both sides agreed on at the end of the last successful sync, plus a
  copy of each `.md` file at that state (the merge ancestor).
- **Plan**: compare local, remote and base per path:

| Local vs base | Remote vs base | Action |
|---|---|---|
| same | changed / new | take remote |
| changed / new | same | send local |
| deleted | same | delete remote |
| same | deleted | delete local (to version history) |
| changed | changed, same hash | nothing |
| changed | changed, different | D7 / D8 |
| deleted | changed (or the reverse) | D9 |

- **Apply**: write to a temp file in the same folder, re-hash the local file, and only then rename over it;
  if the local file changed in between, re-plan that path. A replaced or deleted file is first moved to the
  version history.
- **Version history**: `~/.claude/muya-vault-sync/versions/<timestamp>/<path>`, kept 30 days by default
  (setting: 7 / 30 / 90 days / forever).

`SyncTransport` is the only way the engine talks to a peer: exchange manifests, fetch a file's bytes, send a
notice. Tests use an in-memory implementation.

### 6.3 Device group and the active device

- The group is the set of paired peers with **Sync notes vault with this Mac** switched on at both ends.
  Each group member knows the other's iroh id from the pairing certificate (D13, D14); the pairing messages
  themselves (`PakeInit` / `PakeReply`) are not changed.
- State per group: `active_device` and a counter `epoch`.
- A device **claims** active when the operator starts using it: Muya comes to the front, or a local change
  appears in the vault. To claim it (1) connects to the reachable members, (2) pulls their pending changes,
  (3) sends `claim(epoch + 1)`. The others mark themselves passive.
- If no member is reachable, the claim is **unconfirmed**: the device works normally and the status says so.
  On reconnect the two sides sync; anything changed on both goes through D7–D9.
- A passive device that sees local changes shows a warning ("This Mac is not the active one — <name> is")
  and then claims. Muya does not and cannot block Obsidian from writing; the active flag is a signal and an
  ordering rule, and the conflict rules are the safety net.

### 6.4 Wire protocol

One long-lived iroh connection per peer pair (ALPN `muya/vault-sync/1`), reconnect with backoff.
Frames reuse the project's convention: `u32` length prefix, JSON control frames, raw bytes for file content.

| Frame | Purpose |
|---|---|
| `hello {proto, device, epoch, vault_id}` | Version and group check; mismatch closes the connection |
| `manifest` | Full manifest, or the changed paths since the last one |
| `get {path, hash}` → bytes | Fetch one file; the receiver verifies the hash before applying |
| `changed {paths}` | Realtime notice after a debounced local change |
| `claim {epoch}` / `ack` | Active device hand-over |

`vault_id` is a random id created when a group is first formed and copied to the joining device, so two
unrelated vaults are never merged by accident. On first sync between two non-empty vaults nothing is deleted:
the union is kept and differing files go through D7/D8.

### 6.5 Modes

| Mode | Trigger |
|---|---|
| Realtime | Watcher event, debounced 2 s → `changed` to connected peers |
| Interval (5 / 10 / 25 / 60 min) | Timer in the sync host |
| Manual | "Sync now": pulls from every group member and asks each to pull from this Mac, in any mode |

In every mode a full rescan runs on connect and at least every 30 minutes, because file-system events can
be missed.

### 6.6 Backup

- A list of targets: `{folder, interval (hourly / daily / weekly), enabled}`.
- Each run mirrors the vault one way into `<folder>/<vault name>/current/`; files it replaces or deletes
  there move to `<folder>/<vault name>/versions/<timestamp>/` with the same retention setting.
- Muya writes only inside a subfolder it created and marked with its own marker file. A target without the
  marker in an existing non-empty subfolder is refused.
- A target that is not mounted or not writable is skipped; the status shows the last success and the reason.
- The same exclusions as §6.1 apply, except that `.obsidian/` **is** included in backups.

### 6.7 Surfaces

- RPCs (`muyad/src/rpc_notes_sync.rs`, operator only): `notes_sync.status`, `.set_config`, `.devices`,
  `.set_device`, `.sync_now`, `.conflicts`, `.confirm_deletes`, `.app_active`. Backup RPCs
  (`.backup_targets`, `.set_backup_target`, `.backup_now`) come with P4.
- A status read that follows an acknowledged write shows that write (the panel builds its next write from it).
- `DeviceStatus.addrs` lists only the addresses the operator typed for that device, never learned ones.
- Host: `muyad` gains a sync host started next to `scheduler_host`; it does nothing and opens no socket
  while sync is off.
- UI (Swift): a sheet of its own, opened from Settings > Notes > "Notes vault sync…", built from the same
  parts as Settings. Every control applies at once and the panel then re-reads the status; it refreshes on
  the `notes-sync-changed` event, never by polling. There is no pairing UI: the device list is the bridge's
  paired peers.

```
Notes vault sync
  Sync notes vault                                   [ On ]
    Up to date · active: this Mac · 2 min ago
  Network             [ Any network | Local network only ]     (no default; On is locked until one is chosen)
  Find devices on this network                       [ Off ]   (Local only)
  Mode                                        [ Realtime ▾ ]
  This Mac's name                             [ mac-a      ]
  This Mac's addresses   192.0.2.7:58749, …           [Copy]
DEVICES
  MacBook Air   connected (direct)   [ address… ]    [Sync ✓]
    Waiting: 9 deletions need your review          [Review…]
  Conflicts     2 files kept as copies               [Show]
                                          [Sync now] [Done]
```

- A mass delete waits: "Review…" opens a confirmation that names the count, and only that count is sent
  (`confirm_deletes`).
- The app tells the daemon it became active (`app_active`, at most once per 20 s) so the Mac in use claims
  the group.
- No MCP tools in this PRD.

### 6.8 Security

| Risk | Control |
|---|---|
| Unknown peer | D4 allow-list at handshake; group membership needs a switch on both Macs. Limit found in P0: iroh starts NAT traversal before the handshake hook runs, so a rejected peer that already knows this device's id may learn its current network addresses; it gets no connection and no data. A rejected peer sees a generic lost connection, so the UI cannot tell "not in the group" from a network error |
| TLS provider | The product graph holds both `ring` and `aws-lc-rs`; every `rustls` config must name the ring provider explicitly, as `bridge_remote.rs` does, or it panics at run time |
| Path traversal | Reject absolute paths, `..`, empty components, NUL, `\`; resolve and confirm the result is inside the vault; refuse to write through a symlinked parent; open with `O_NOFOLLOW` |
| Resource exhaustion | Limits on file size, files per sync, manifest size, concurrent transfers |
| Third parties in transit | Content is end-to-end encrypted by iroh. In **Any network** mode the device id and relay address are published to the iroh project's discovery service, and a relay can see IP addresses, timing and volume. The switch text says this. **Local network only** uses neither |
| Local discovery (mDNS, opt-in, **Local network only**) | **Decided: an explicit opt-in switch, default off** (`lan_discovery` in the sync settings, `notes_sync.set_config`). Reason: while it runs the device multicasts its long-lived public key to every network it joins, so a stable identifier follows the Mac across Wi-Fi networks, including untrusted ones; that must be the operator's choice, not a side effect of "Local network only". Without the switch the process holds no UDP 5353 socket and announces nothing; devices connect by typed or learned address. The switch is used only when sync is on, the network mode is **Local network only** and `lan_discovery` is true; **Any network** with the switch on still uses no mDNS. Changing it while sync runs restarts the endpoint, like a network change. `notes_sync.status` reports the configured value (`lan_discovery`) and whether discovery actually runs (`lan_discovery_running`; configured on can still be off when mDNS cannot start). `iroh-mdns-address-lookup` 0.6.1 (swarm-discovery) multicasts on UDP 5353, IPv4 and IPv6, service `_muya-notes._udp.local`. **What is announced when it is on:** (a) the device's long-lived public key (the endpoint id, the same key as its bridge identity), every IP address its endpoint listens on (Wi-Fi, Ethernet, VPN, virtual interfaces) and the UDP port, continuously, on every network it joins, **including untrusted Wi-Fi**; the stable key lets anyone on those networks recognise the device across networks. (b) Announcing starts as soon as the switch is on and sync is enabled, even with no group member. (c) The service name plus the key-derived instance name (`<key>._muya-notes._udp.local`) identify a Muya user on the LAN. (d) No host name, user name, vault name, relay URL or note data is announced. The device also sends PTR queries for the service name, which reveal only its source address. Announcing cannot be separated from looking up while keeping discovery useful (an announcement is how the other Mac learns our address). **Real delay:** the crate waits 10 s (`MIN_LOOKUP_DURATION`) before it gives up on an id that never answers; measured 10.00 s on this build. A dial with no typed or learned address therefore gives up after 4 s (`LOOKUP_WAIT`, a client-side bound, no extra multicast) and takes the normal unreachable backoff (`tick x 2^fails`, at most 5 min); a live peer is found in about a second. Jobs run one after another, so a reachable member queued behind such a member waits up to those 4 s once (measured 4.03 s); typed addresses are unaffected. **mDNS is best effort:** if its sockets cannot be opened, the endpoint is built again without it, one `notes_sync.lan_discovery` audit line says discovery is off, `lan_discovery_running` is false, and typed and learned addresses keep working. **Addresses from mDNS are filtered:** the lookup is wrapped (`LanOnly` in `sync_net.rs`) and every resolved address that is not `learnable() && private()` (the same two functions that judge peer-taught addresses) is dropped; an item with no address left is dropped whole. A LAN host therefore cannot make us send QUIC handshake packets to loopback, link-local (cloud metadata), public or unspecified addresses by announcing a member's key. **What remains:** a LAN host can still announce a member's key with another *private* address (another host on the LAN or overlay); that costs a few UDP datagrams and a delayed dial, it gets no data (the connection needs the pinned key on the far side), it cannot make us dial a non-member (dials start only from the directory's members; an unknown id that finds us is refused at the handshake), and it does not displace the typed address, which is tried alongside. **Consequence:** LAN discovery finds peers only on private-range IPv4 (10/8, 172.16/12, 192.168/16), CGNAT (100.64/10) or IPv6 ULA (fc00::/7) addresses; a LAN that hands out only global IPv6 addresses needs a typed address. Sync off, **Any network**, or the switch off means no mDNS socket |
| Corrupt or hostile content | Hash verified before apply; version history before any overwrite |
| Audit | One audit line per group change, claim, sync run (counts only) and conflict; never file contents |

Changes touching the allow-list or path checks need a negative control (disable the check, show the test
fails) before they ship.

## 7. Phases

| Phase | Content | Done when |
|---|---|---|
| P0 Spike (throwaway) | `iroh` inside `muyad`: builds with the existing `rustls`/`ring` setup, two throwaway daemons connect, id binding to the bridge identity, binary size and build time measured, licence and advisory check | Numbers and a go / no-go recorded in the progress file |
| P1 Engine | §6.1–6.2 in `muya-core` with an in-memory transport | Unit tests cover every row of the plan table, D7–D9, path rules |
| P2 Transport and group | §6.3–6.5, RPCs, sync host | Two throwaway stacks sync on one machine |
| P3 UI | §6.7 panel and settings | `verify-vault-sync.sh` drives it through the debug socket |
| P4 Backup | §6.6 | Verify script covers a present and a missing target |
| P5 Hardening | Limits, audit, negative controls, docs, CHANGELOG | All AC green with evidence |

If P0 is a no-go, stop and return to the operator; P1 is unaffected.

## 8. Acceptance criteria (binary)

- [ ] AC1: With sync off, `muyad` opens no iroh endpoint and writes nothing in the vault.
- [ ] AC2: A file created, edited, renamed or deleted on A appears the same on B (realtime mode) within 10 s
  while both are connected.
- [ ] AC3: Interval mode syncs on the chosen interval and not before; "Sync now" syncs at once.
- [ ] AC4: Changes made on both sides while disconnected reconcile on reconnect; non-overlapping edits to one
  `.md` merge into one file.
- [ ] AC5: Overlapping edits to one `.md` leave both versions (one as a conflict copy), no merge markers.
- [ ] AC6: Delete on A + edit on B keeps the file on both.
- [ ] AC7: Every file replaced or deleted by sync is present in the version history.
- [ ] AC8: A peer that is paired but not in the group is rejected at handshake; removing a device from the
  group stops sync at once. Negative control recorded.
- [ ] AC9: Manifests and `get` requests with `..`, absolute paths or a symlinked parent are refused and
  nothing is written outside the vault. Negative control recorded.
- [ ] AC10: `.obsidian/`, `.smart-env/`, `.trash/` and symlinks are never transferred.
- [ ] AC11: Claiming active pulls pending changes first; the other device shows passive; with the peer
  unreachable the status shows an unconfirmed claim.
- [ ] AC12: **Local network only** never connects to a relay or public discovery service (none is configured). LAN discovery (mDNS) is an opt-in, default off: with it off the daemon holds no UDP 5353 socket and announces nothing; with it on, addresses supplied by mDNS are filtered with the rule for peer-taught addresses (only `learnable` and private ones are used), so loopback, link-local, public and unspecified addresses are never dialed because of a LAN announcement. A LAN host can still announce a member's key with another private address (§6.8); it gets no data and does not displace the typed address.
- [ ] AC13: Backup mirrors to a target, keeps replaced files under `versions/`, skips a missing target with a
  visible reason, and refuses an unmarked non-empty folder.
- [ ] AC14: First sync of two different non-empty vaults deletes nothing.
- [ ] AC15: `verify-vault-sync.sh` passes on throwaway stacks; `cargo test --workspace` and
  `bash app/build.sh test` pass.

## 9. Left to the builder

File and type names inside the new modules, the exact debounce and backoff numbers, manifest JSON layout,
limit values, the backup marker file, and wording of UI strings.

Known touch points in existing code: `vault.rs` keeps `resolve_vault_path` private, so the sync host needs a
small public accessor; `watcher.rs` is built around project roots with its own noise filter and a 1.5 s
debounce, so the vault gets its own watcher instance rather than a shared one.

## 10. Open risks

| Risk | Handling |
|---|---|
| `iroh` may clash with the daemon's own `rustls` crypto provider, or weigh too much | P0 measures it; no-go returns to the operator |
| Hole punching fails on some networks (blocked UDP) and public relays are rate-limited | Status shows "direct" or "relayed"; own relay later (§11) |
| macOS sleep/wake, Wi-Fi change, and the Local Network permission prompt for mDNS are unverified | Tested on real hardware in P2 |
| Both Macs must be awake together | Stated in the UI; unconfirmed claim + conflict rules cover the gap |
| Obsidian has the file open while sync replaces it | Re-hash before rename; version history; observed in P2 |

## 11. Later

- Own relay with a mailbox (holds encrypted changes for a sleeping device). `iroh` accepts a custom relay,
  so the transport change is configuration; the mailbox is new work and a new PRD.
- Optional `.obsidian/` sync; standard vault skeleton; MCP tools for agents.

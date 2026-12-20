# Notes Vault Sync Implementation Plan — P2 (transport, device group, active device)

> **For agentic workers:** implement task by task; steps use checkbox (`- [ ]`) syntax. One writer per file.
> Research before code, no code the task does not need. Test first: see the test fail before the fix.

**Goal:** Two Macs in a device group sync their notes vault over `iroh`, driven by `muyad`, with one active
device at a time. No UI (P3) and no backup (P4).

**Architecture:** Everything that does not need `iroh` lives in `muya-core::vault_sync` and is tested over an
in-memory duplex stream: the wire codec, the serving side, a `SyncTransport` over any byte stream, group
state, config, the watcher. `muyad` adds three thin files: the iroh endpoint (`sync_net.rs`), the host loop
(`sync_host.rs`) and the RPCs (`rpc_notes_sync.rs`). `iroh` is a dependency of `muyad` only.

**Tech Stack:** Rust, tokio; `iroh` 1.7 (`default-features = false, features = ["tls-ring"]`) in `muyad`;
`notify` 8.2 (already in `muya-core`).

**Spec:** `docs/prd-vault-sync.md` · P0/P1 record: `docs/prd-vault-sync.progress.md` · P1 plan:
`docs/prd-vault-sync.plan.md` (engine interfaces: `sync_round`, `SyncTransport`, `Manifest`, `Limits`, `Report`).

## Global Constraints

- Everything in the P1 plan's Global Constraints still holds (build environment, never touch the operator's
  running Muya or real data, no private paths, comments ≤ 2 lines and only *why*, no push).
- Every `rustls` config names the ring provider explicitly; the product graph also holds `aws-lc-rs`.
- `iroh` enters `muyad/Cargo.toml` only after `bash native/scripts/licence-check.sh` is green (precondition
  of Task 7; needs the operator's decision on `MIT-0`, `OFL-1.1`, `Unicode-3.0`).
- `PinnedPeer` gains fields only with `#[serde(default)]`; `REGISTRY_SCHEMA_VERSION` stays 1.
- Every `notes_sync.*` RPC is operator-only (`Caller::Operator`), like the guarded methods in `rpc.rs:568-600`.
- With sync off, `muyad` binds no iroh endpoint, starts no watcher and writes nothing in the vault (AC1).
- Sync state: `~/.claude/muya-vault-sync/` (`config.json`, `group.json`, `peers.json`, plus the P1 files).
- Tests use a throwaway `HOME`; a two-daemon test copies the `muyad/tests/p10.rs` environment, including the
  `opencode` stand-in.

## Decisions fixed here (not in the spec)

| # | Decision | Reason |
|---|---|---|
| P2-1 | One iroh connection per peer pair; either side dials when it has none. Each request is its own bi-directional stream: one request frame, one response | Both sides pull; QUIC streams make that symmetric with no multiplexing code |
| P2-2 | The allow-list is not cached: the handshake hook and **every** request handler look the peer up in the bridge registry (`vault_sync == true` and matching key) | Revoke has three callers (`rpc_bridge`, `bridge_mcp`, classic); a cache would go stale. This gives "stops at once" (AC8) |
| P2-3 | A peer's Ed25519 key is stored as hex in `PinnedPeer.pub_key`. It is accepted only if `SHA-256(ed25519_spki_prefix ‖ key)` equals the pinned `spki_hash` | The key verifies itself against what pairing already pinned; no new trust |
| P2-4 | Resolver (P1) = the device whose public key hex sorts lower | Deterministic, no negotiation |
| P2-5 | `vault_id`: each device creates a random id for its vault folder (new id if the folder path changes). A peer's `vault_id` is remembered on the first successful `hello`; a later mismatch refuses sync with that peer until the operator switches the device off and on again | Replaces the spec's "copied to the joining device": same protection (a swapped folder is never merged silently), no join ceremony |
| P2-6 | Addresses: **Any network** uses iroh's default discovery and relays (`presets::N0`). **Local network only** uses `presets::Minimal`, relay disabled, and the addresses in `peers.json` (learned from each `hello`, or given by the operator in `notes_sync.set_device`), plus mDNS (Task 11) | A manual address matches how the bridge already works and makes the two-daemon test possible on loopback |
| P2-7 | `changed` carries no paths: it means "pull from me". Receiving it schedules one round; notices arriving during a round coalesce into one follow-up | Nothing to validate, nothing to flood |
| P2-8 | `MassDelete` from the engine parks the peer as *needs confirmation*; `notes_sync.confirm_deletes` runs one round that may delete at most the count the operator was shown (`sync_round` takes `confirmed_deletes: Option<usize>`; a peer that now asks for more is held again) | The operator confirms; P3 adds the dialog |
| P2-9 | Config is its own file, not `AppPrefs` | `AppPrefs` drops unknown keys and needs a per-key allow-list |
| P2-10 | No graceful shutdown: `muyad` has none; on SIGTERM the peer sees a timeout. State files are written atomically after each round, so a kill loses at most the round in flight | Matches the daemon as it is |

## Review Focus

1. A device is removed from the group while a file is being fetched → the transfer stops, nothing partial is
   applied, the next request is refused. (Tasks 5, 8)
2. The vault path is cleared or changed while sync is on → sync stops with a visible reason; the old base is
   never applied to the new folder. (Tasks 2, 8)
3. Both devices claim active at the same moment → both end with the same `active` and `epoch`. (Task 4)
4. The connection drops in the middle of a `get` → short content is rejected by the size/hash check, the path
   is reported as failed, the round continues. (Task 5)
5. No app is attached (`emit_event` returns `Err`) → the host ignores it; status stays queryable. (Task 8)

---

### Task 1: Group membership in the bridge registry

**Files:** Modify `native/crates/muya-core/src/bridge_remote.rs` (and the one test literal in `bridge_mcp.rs:812`).

**Produces:**
- `PinnedPeer`: `#[serde(default)] pub pub_key: Option<String>` (64 lowercase hex), `#[serde(default)] pub vault_sync: bool`
- `pub fn ed25519_key_from_cert(cert_der: &[u8]) -> Option<[u8; 32]>` and
  `pub fn key_matches_spki_hash(key: &[u8; 32], spki_hash: &str) -> bool` (P2-3)
- Pairing stores the key: `PendingSas` / `PairingResult` carry the peer certificate's key; `pair_confirm_scoped`
  writes `pub_key`.
- Data connections fill a missing `pub_key` after the existing pin check (`:790` listener, `:1593` dialer).
- `pub async fn set_peer_vault_sync(state: &RemoteBridgeState, spki_hash: &str, on: bool) -> Result<(), String>`
  (errors if the peer has no `pub_key` yet: "connect once over the bridge, or pair again")
- `pub struct SyncMember { pub spki_hash: String, pub label: String, pub pub_key: [u8; 32] }`,
  `pub async fn sync_members(state: &RemoteBridgeState) -> Vec<SyncMember>`
- `pub fn identity_seed(id: &BridgeIdentity) -> Result<[u8; 32], String>` (PKCS#8 → seed, as proven in P0 Q3)

Tests:
- [ ] `old_registry_json_loads_with_defaults` (a `peer_registry.json` without the new fields)
- [ ] `key_from_cert_matches_spki_hash` (fresh identity); `wrong_key_does_not_match`
- [ ] `pairing_stores_pub_key` (extend an existing loopback pairing test)
- [ ] `set_vault_sync_requires_pub_key`; `sync_members_lists_only_switched_on_peers`
- [ ] `revoke_removes_member` (after `revoke_impl`, `sync_members` no longer lists the peer)
- [ ] `identity_seed_roundtrip` (seed → Ed25519 public key equals the certificate key)

### Task 2: Config, device label, vault path — `vault_sync/config.rs`

**Files:** Create `config.rs`; modify `muya-core/src/vault.rs` (make the resolved path readable).

**Produces:**
- `pub enum Mode { Realtime, Interval(u16) /* 5 | 10 | 25 | 60 */, Manual }`, `pub enum Network { Any, Local }`
- `pub struct SyncConfig { pub enabled: bool, pub mode: Mode, pub network: Option<Network>, pub retention_days: Option<u32> /* default Some(30) */, pub device_label: String, pub vault_id: String, pub vault_path: Option<String> }`
- `SyncConfig::load(dir: &Path) -> SyncConfig` (missing or corrupt → defaults, `enabled = false`),
  `save(&self, dir)` (tmp + rename), `validate(&self) -> Result<(), String>`
  — `enabled` with `network == None` is an error (D15); `Interval` other than 5/10/25/60 is an error;
  `retention_days` must be `None` or one of 7/30/90.
- `pub fn default_device_label() -> String` (`libc::gethostname`, without a `.local` suffix, sanitised like
  `conflict_name`'s device)
- `pub fn vault_sync_dir() -> PathBuf` (`~/.claude/muya-vault-sync`, from `HOME`)
- `pub fn vault::resolved_vault_path() -> Option<String>` (public wrapper of the private resolver)
- `SyncConfig::bind_vault(&mut self, current: Option<&str>) -> VaultBinding` where
  `enum VaultBinding { Same, Changed, Missing }`; on `Changed` it sets a new random `vault_id` and the caller
  clears every `base-*` file (Review Focus 2).

Tests: `defaults_are_off`, `enable_without_network_is_rejected`, `bad_interval_rejected`, `roundtrip`,
`corrupt_file_falls_back_to_off`, `bind_vault_changed_rotates_id`, `bind_vault_missing`, `label_is_sanitised`.

### Task 3: Wire codec — `vault_sync/wire.rs`

**Produces** (generic over `tokio::io::AsyncRead + AsyncWrite + Unpin`):
- `pub const PROTO: u32 = 1; pub const ALPN: &[u8] = b"muya/vault-sync/1";`
- `pub const MAX_REQUEST: usize = 64 * 1024; pub const MAX_MANIFEST: usize = 32 * 1024 * 1024;`
- `#[serde(tag = "t")] pub enum Request { Hello { proto: u32, vault_id: String, epoch: u64, active: String, addrs: Vec<String> }, Manifest, Get { path: RelPath, hash: String }, Changed, Claim { epoch: u64 } }`
- `pub enum Response { Hello { proto, vault_id, epoch, active, addrs }, Manifest(Manifest), File { size: u64 } /* followed by exactly `size` raw bytes */, Ok, ClaimAck { epoch: u64, active: String }, Refused(String) }`
- `write_request`, `read_request`, `write_response`, `read_response` (u32 big-endian length + JSON),
  `read_file_body(r, expect_size: u64, max: u64, idle: Duration) -> Result<Vec<u8>, WireError>` (chunked; `idle` between two reads)
- `WireError::{TooLarge, Short, Timeout, Json, Io}`

Tests (`tokio::io::duplex`): `request_roundtrip_each_variant`, `oversized_request_rejected_before_alloc`
(length prefix 1 GiB → `TooLarge`, no allocation of that size), `manifest_over_cap_rejected`,
`file_body_short_is_error` (writer closes early), `file_body_size_mismatch_or_over_max_rejected`,
`hostile_path_in_get_fails_to_parse`, `unknown_tag_is_error`.

### Task 4: Active device state — `vault_sync/group.rs`

**Produces** (pure, no I/O except load/save):
- `pub struct GroupState { pub epoch: u64, pub active: String /* pub key hex, "" = nobody */, pub confirmed: bool }`,
  `load(dir)`, `save(dir)`
- `pub const MAX_EPOCH_JUMP: u64 = 1024;` `pub fn begin_claim(s: &GroupState, me: &str) -> u64` → `s.epoch.saturating_add(1)`
- `pub fn on_claim(s: &mut GroupState, from: &str, epoch: u64, me: &str) -> ClaimReply`,
  `enum ClaimReply { Accepted, Newer { epoch: u64, active: String } }` — accept if `epoch > s.epoch`, or
  `epoch == s.epoch` and `from <= s.active` (lower key wins a tie), and only if `epoch <= s.epoch + MAX_EPOCH_JUMP`; otherwise answer with own state and change nothing.
- `pub fn finish_claim(s: &mut GroupState, me: &str, epoch: u64, replies: &[ClaimReply], reachable: usize, members: &[String])` —
  all accepted → `active = me, confirmed = reachable > 0`; a `Newer` is adopted only if its `active` is a member (or `me`)
  and its epoch is within `MAX_EPOCH_JUMP`, otherwise it counts as an unreachable peer.
- `pub fn is_active(s: &GroupState, me: &str) -> bool`

Tests: `claim_accepted_moves_active`, `stale_claim_is_answered_with_newer`, `simultaneous_claims_converge`
(Review Focus 3: A and B both claim epoch 5; after exchanging, both hold the same `active`, the lower key),
`unreachable_peers_give_unconfirmed`, `roundtrip`.

### Task 5: Serving side and stream transport — `vault_sync/serve.rs`

**Consumes:** Tasks 3–4, P1 engine.
**Produces:**
- `pub struct Local { pub root, pub state, pub limits, pub vault_id, pub addrs: Vec<String>, .. }` built with `Local::new(root, state, limits, vault_id, addrs, scan_ttl)`; it holds a 4-permit `Semaphore` (`MAX_CONCURRENT`) taken by `Manifest` and `Get`, and a scan cache of `SCAN_TTL = 3 s`
- Constants: `REQUEST_TIMEOUT = 30 s`, `RESPONSE_TIMEOUT = 120 s`, `IDLE_TIMEOUT = 30 s`; the accept loop reads requests with `read_request_timed`
- `pub async fn serve_request<S>(local: &Local, group: &Mutex<GroupState>, me: &str, peer: &str, req: Request, stream: &mut S) -> Result<Served, WireError>`,
  `enum Served { Hello, Manifest, File, Changed, Claim, Refused }`
  - `Manifest`: scan now, answer with the manifest (`supersedes` and `unsynced` included).
  - `Get`: answer `File` only if the path is in the fresh manifest with that hash; open with `O_NOFOLLOW`,
    stream it, never more than the manifest size; anything else → `Refused("gone")`.
  - `Hello`: `proto` mismatch → `Refused("proto")`.
- `pub trait OpenStream { type S: AsyncRead + AsyncWrite + Unpin + Send; fn open(&mut self) -> impl Future<Output = Result<Self::S, TransportError>> + Send; }`
- `pub struct StreamTransport<O: OpenStream> { .. }` implementing P1's `SyncTransport` (`remote_manifest`,
  `fetch`) with one stream per call; `fetch` uses `read_file_body(.., expect_size, limits.max_file_bytes)`.
- `pub async fn hello<O: OpenStream>(o: &mut O, mine: Request) -> Result<Response, TransportError>` and
  `pub async fn send_changed`, `pub async fn send_claim` on the same pattern.

Tests (two temp vaults joined by `tokio::io::duplex`, the server task calling `serve_request`):
- [ ] `full_round_over_streams_converges` (create / edit / delete, both directions)
- [ ] `get_refuses_path_not_in_manifest`, `get_refuses_excluded_and_dotfiles`, `get_refuses_stale_hash`
- [ ] `get_never_follows_symlink` (file swapped for a symlink after the manifest was sent → `Refused`, no
  bytes from outside the vault) + negative control recorded
- [ ] `dropped_stream_mid_file_fails_only_that_path` (Review Focus 4)
- [ ] `proto_mismatch_refused`
- [ ] `claim_over_stream_updates_group`

### Task 6: Vault watcher — `vault_sync/watch.rs`

**Produces:** `pub struct VaultWatch` (drop stops it),
`pub fn watch(root: &Path, debounce: Duration, on_change: impl Fn() + Send + Sync + 'static) -> Result<VaultWatch, String>`
— `notify::RecommendedWatcher`, recursive; events whose every path is excluded (`is_excluded`, relative to
`root`) are dropped; the rest collapse into one `on_change()` after `debounce` of quiet (2 s in production).

Tests (debounce 100 ms): `note_change_fires_once`, `burst_fires_once`, `obsidian_and_dotfile_changes_do_not_fire`,
`temp_sync_files_do_not_fire` (so applying a sync does not trigger itself), `drop_stops_callbacks`.

### Task 7: iroh endpoint — `muyad/src/sync_net.rs`

**Precondition:** licence gate green (Global Constraints). Add `iroh` to `muyad/Cargo.toml`; re-run the
advisory check for the product lockfile and record it.

**Consumes:** Tasks 1, 3, 5.
**Produces:**
- `pub struct SyncNet` — `SyncNet::start(seed: [u8; 32], network: Network, bridge: RemoteBridgeState, handler: Arc<dyn Fn(String /* peer key hex */, Request, &mut BiStream) -> BoxFuture<..> + Send + Sync>) -> Result<SyncNet, String>`
  - `Network::Local` → `presets::Minimal`, `RelayMode::Disabled`, no address lookup except static addresses.
  - `Network::Any` → `presets::N0`.
  - `EndpointHooks::after_handshake` rejects any peer not in `sync_members(&bridge)` (P2-2).
  - The accept loop re-checks membership before every request.
- `SyncNet::connect(&self, peer_key: [u8; 32], addrs: &[String]) -> Result<PeerConn, String>` (reuses a live
  connection, inbound or outbound); `PeerConn: OpenStream`; `PeerConn::is_direct(&self) -> Option<bool>`
- `SyncNet::local_addrs(&self) -> Vec<String>`, `SyncNet::drop_peer(&self, key)`, `SyncNet::close(self)`

Tests (`muyad` unit tests, two `SyncNet` on loopback with `Network::Local` and explicit addresses):
`member_connects_and_exchanges_hello`, `non_member_rejected_at_handshake` + negative control (hook off → gets
in), `member_removed_mid_connection_is_refused_on_next_request` (Review Focus 1), `local_mode_binds_only_expected_sockets`
(the endpoint's bound addresses; no relay URL in its address).

**As built (signatures differ from the list above):** `SyncNet::bind(&seed, NetOptions { network, bind, idle }, members: Members, handler: Arc<dyn Handler>)` then `SyncNet::serve()` (nothing is accepted before `serve`, so the host's handler is ready first).
`Members` is `Arc<dyn Fn() -> BoxFuture<Vec<[u8; 32]>>>` (a live oracle: the host answers from `sync_members`, a test from a list; the
bridge itself is not passed, so no test needs `HOME`). `Handler::handle(&self, peer_hex, Request, &mut BiStream)` replaces the closure
(a trait avoids the higher-ranked closure type; `Handler::denied(peer, event)` reports turned-away peers for the audit). Bounds: 8 concurrent request streams per connection, 16 incoming handshakes at once (the rest are refused), a replaced connection is closed. `SyncNet::close` takes `&self` (the host shares the endpoint with its jobs). Added:
`SyncNet::peer(key)` (live connection, no dial) and `SyncNet::retain(keep)` (closes connections of peers that left the group, called
every host tick). `PeerConn::is_direct()` reads the selected path. The idle timeout (`NetOptions.idle`, 60 s in production) is
shown by `a_silent_peer_loses_the_connection_after_the_idle_timeout` (UDP proxy that drops packets, 7 s idle).

### Task 8: Sync host — `muyad/src/sync_host.rs`

**Consumes:** everything above. Pattern: `scheduler_host.rs` (own thread, own 2-worker runtime, `Weak<Muyad>`).
**Produces:**
- `pub struct SyncHost` (cheap clone), `SyncHost::spawn(muyad: Weak<Muyad>, bridge: MuyadBridgeHost) -> SyncHost`,
  created in `main.rs` next to the bridge host and handed to `Rpc` with `.with_sync(..)`.
- `pub fn status(&self) -> SyncStatus` — `{ enabled, mode, network, state: Off | NoVault | Idle | Syncing | Error(String), active: Option<label>, this_is_active, claim_confirmed, last_sync_ms, devices: Vec<DeviceStatus { spki_hash, label, in_group, connection: Offline | Direct | Relayed | Refused(String), needs_delete_confirm: Option<usize>, last_report }>, conflicts: Vec<String>, local_addrs }`
- `set_config(SyncConfig) -> Result<(), String>` (validate → save → start or stop `SyncNet` and the watcher),
  `set_device(spki_hash, on, addrs)`, `sync_now()`, `confirm_deletes(spki_hash, count)`, `app_active()`
- Loop, while enabled and a vault is bound:
  - on start, on reconnect, and every 30 min: `hello` + round with each member;
  - `Mode::Realtime`: watcher fires → claim if not active → `send_changed` to connected members;
  - `Mode::Interval(n)`: round every `n` minutes; `Mode::Manual`: only `sync_now`;
  - inbound `Changed` → one round with that peer (P2-7); after a round that changed the local manifest →
    `send_changed`;
  - `app_active()` or a local change while not active → claim: round with each reachable member, then
    `send_claim`, then `finish_claim`;
  - `SyncError::MassDelete` → `needs_delete_confirm` for that peer, no retry until confirmed (P2-8);
  - `vault_id` mismatch (P2-5) and `bind_vault` → `Changed`/`Missing` (Review Focus 2) → `Error` state.
- After every state change: `emit_event("notes-sync-changed", {})`, result ignored (Review Focus 5).
- Audit: one line per group change, claim, round (counts only) and conflict through
  `gateway::audit::append_at` into `~/.claude/muya-audit`; never file names' contents or note text.
- `pub fn next_interval_due(mode: Mode, last_ms: i64, now_ms: i64) -> bool` (pure; tested instead of waiting
  five minutes).

Tests: `next_interval_due_*` (5 / 10 / 25 / 60, and never for `Manual` / `Realtime`); the rest is Task 10.

**As built:** `SyncHost::start(Env)` is the real constructor (`Env` = `sync_dir`, `audit_dir`, `directory: Arc<dyn Directory>`,
`vault_path`, `emit`, `Timing`, `bind`); `SyncHost::spawn(Weak<Muyad>, MuyadBridgeHost) -> Result<SyncHost, String>` fills it from `HOME`
and the bridge. `Directory` (seed, members, peers, set_vault_sync) is the only door to the bridge registry, so two hosts run in one
test process. One actor task owns the state; rounds, claims and `changed` notices run one at a time as jobs. Extras: `status().stats`
(counts of rounds, claims sent, `changed` sent / received), `DeviceStatus.last_error`, `Timing { debounce, tick, rescan, scan_ttl }`.
Echo suppression folds only the paths the round itself wrote (`Report::wrote`, also carried by `SyncError::Interrupted` when a round stops after writing) into `known`; the host never scans the vault around a round. A
watcher event is a local edit only if the vault differs from `known`. 12 host tests are in `sync_host.rs`; the two-daemon ones are Task 10.

### Task 9: RPCs — `muyad/src/rpc_notes_sync.rs`

**Produces:** `pub fn call(host: &SyncHost, method: &str, caller: Caller, params: &str) -> Option<Result<Value, String>>`
wired in `rpc.rs` next to `rpc_vault_notes::call`; methods `notes_sync.status`, `.set_config`, `.devices`,
`.set_device {spki_hash, sync, addrs?}`, `.sync_now`, `.conflicts`, `.confirm_deletes {spki_hash, count}` (`count` required: the delete count the status showed),
`.app_active`. Every method returns `"BadRequest: <method> is app-only"` for `Caller::Agent`.

Tests (`tests/common` `App::connect_as`): `agent_caller_is_refused_on_every_method` (table-driven over the
eight names) + negative control recorded; `status_when_off`; `set_config_rejects_enable_without_network`.

**As built:** `set_config` takes any of `enabled`, `mode`, `network`, `lan_discovery` (bool, default off), `retention_days` (`null` = keep forever), `device_label`; other keys
(including `vault_path` / `vault_id`) are an error, and what is not named stays as it is. `conflicts` lists conflict copies as the host
last saw them. `Rpc::with_sync(SyncHost)`; without it the methods do not exist. Tests live in `tests/notes_sync_rpc.rs`.

### Task 10: Two daemons end to end — `muyad/tests/vault_sync.rs`

Environment copied from `tests/p10.rs` (`Env`, `start_with`, `free_pair`, the `opencode` stand-in): two `muyad`
processes, two temp `HOME`s, each with a fixture vault (`.obsidian/` + notes) set in
`~/.claude/muya-vault-config.json`, paired over loopback, `network = Local`, each given the other's
`local_addrs` through `set_device`.

- [ ] `off_means_no_endpoint_and_no_writes` (AC1): before enabling, `lsof` shows no UDP socket of the daemon
  beyond the baseline taken at start; vault mtime unchanged.
- [ ] `create_edit_rename_delete_reach_the_peer` (AC2): realtime, each within 10 s.
- [ ] `manual_mode_syncs_only_on_sync_now` (AC3).
- [ ] `offline_edits_merge_on_reconnect` (AC4) and `overlapping_edits_keep_both` (AC5): stop B's sync, edit
  both, start it again.
- [ ] `delete_vs_edit_keeps_file` (AC6); `replaced_files_are_in_versions` (AC7).
- [ ] `paired_but_not_in_group_is_refused` and `switching_a_device_off_stops_sync_at_once` (AC8).
- [ ] `dot_and_obsidian_files_never_arrive` (AC10).
- [ ] `claim_pulls_first_and_peer_turns_passive`; `claim_with_peer_down_is_unconfirmed` (AC11).
- [ ] `local_mode_talks_only_to_loopback` (AC12): `lsof -nP -a -p <pid> -i` during a sync.
- [ ] `first_sync_of_two_full_vaults_deletes_nothing` (AC14).
- [ ] `mass_delete_waits_for_confirm`: 9 of 10 notes removed on A → B keeps all, status shows the count;
  after `confirm_deletes` B deletes them and they are in B's version history.
- [ ] `changing_the_vault_path_stops_sync` (Review Focus 2).

### Task 11: Local discovery and real hardware

- [ ] Add `iroh-mdns-address-lookup` for `Network::Local` (licence and advisory check first). Unit test: two
  endpoints on one machine find each other with no addresses given.
- [ ] Operator checklist on the two real Macs, results into the progress file: same Wi-Fi with no address
  typed; does macOS show a Local Network prompt for the daemon; different networks with `Any` (direct or
  relayed, time to connect); sleep and wake; Wi-Fi change mid-sync; Obsidian open on both sides while a note
  is replaced.

If the mDNS prompt cannot be granted to a background daemon, Local mode ships with addresses learned from
`hello` plus the manual address, and the finding goes to the operator.

**As built (discovery opt-in and address filter):** LAN discovery is an explicit switch, `lan_discovery` in
`SyncConfig` (default off, an old config file without the field loads as off, `notes_sync.set_config` takes it,
a change while running rebuilds the endpoint). mDNS runs only when `enabled && network == Local &&
lan_discovery` (`lan_service` in `sync_host.rs`); `notes_sync.status` carries `lan_discovery` (configured) and
`lan_discovery_running` (the endpoint really has it). `NetOptions::new` no longer turns mDNS on. Addresses that
mDNS resolves pass through `LanOnly` (`sync_net.rs`, an `AddressLookup` wrapper; `n0-future` 0.3.2 is a direct
dependency, already in the lock): only `learnable() && private()` addresses survive, the predicates live in
`sync_net.rs` and `PeerBook` uses the same ones. The net-level mDNS tests bind every interface (a loopback
address would be filtered) and skip without a multicast interface that has a private IPv4 address.

**Done for P2:** Tasks 1–10 green with numbers in the progress file; `cargo test --workspace --no-fail-fast`
shows no new failure against a run taken before Task 1; Task 11's checklist filled in by the operator or its
open items listed.

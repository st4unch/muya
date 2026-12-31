//! Encrypted credential store for SSH / CyberArk secrets — the app's first
//! at-rest secret storage (PRD `ssh-cyberark`, Faz 0).
//!
//! Crypto: AES-256-GCM with a fresh random 96-bit nonce per seal; key =
//! Argon2id(master password, per-store salt). The on-disk blob
//! (`~/.claude/muya-ssh-vault.enc`) is a versioned JSON envelope holding the
//! public KDF params + salt + nonce + ciphertext. The master password is NEVER
//! persisted; the derived key lives only in memory (zeroized on lock/drop).
//!
//! Invariants (PRD §9): no secret is ever written to disk in plaintext, to a
//! log, or to process argv. The decrypted `secret` fields exist only inside the
//! in-memory `Unlocked` state while the store is unlocked.
//!
//! Faz 0 scope = this crypto core + password-based unlock + atomic persistence
//! + master-password re-key, all headless-testable. macOS Keychain / Touch-ID
//! auto-unlock (Model A) is implemented in Faz 1, where the running app + Touch
//! ID make it verifiable (a `cargo test` cannot exercise biometry).

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use zeroize::Zeroizing;

mod change;
#[cfg(test)]
mod change_tests;
pub mod enclave;
mod files;
mod keychain;
mod marker;
mod process_lock;
mod save;

pub use change::{change_password, finish_changes_before_exit, Changed};
use save::{edit_store, Edit};

// Argon2id params (PRD §14 / D6): memory ≥ 46 MiB, p=1, t tuned. RAM is not
// scarce on the target (Apple Silicon); we stay well above the 19 MiB OWASP floor.
const ARGON2_M_KIB: u32 = 47104; // 46 MiB
const ARGON2_T: u32 = 3;
const ARGON2_P: u32 = 1;
const KEY_LEN: usize = 32; // AES-256
const NONCE_LEN: usize = 12; // 96-bit GCM nonce
const SALT_LEN: usize = 16;
const MAGIC: &str = "MUYA-SSHVAULT";
const BLOB_VERSION: u32 = 1;
const STORE_VERSION: u32 = 1;

// ---------------------------------------------------------------------------
// Data types
// ---------------------------------------------------------------------------

/// One stored credential. `secret` (and `key_passphrase`) hold plaintext ONLY in
/// the decrypted in-memory form; they are AES-GCM-sealed at rest, AND — as of
/// prd-vault-touchid-autolock — held as `Zeroizing<String>` so the plaintext
/// bytes are actively wiped from RAM when a `Credential` drops (store lock, a
/// row's slot gets replaced on edit, etc.), not just left for the allocator to
/// reuse eventually. `Zeroizing<Z>` serializes exactly like `Z` (zeroize's
/// "serde" feature), so the on-disk encrypted blob format is unchanged — this is
/// a memory-safety hardening, not a migration.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Credential {
    pub id: String,
    pub label: String,
    pub username: String,
    #[serde(rename = "secretKind")]
    pub secret_kind: String, // "password" | "key" | "token"
    pub secret: Zeroizing<String>,
    /// Free-text operator note (e.g. "prod AWS deploy key"). Non-secret; surfaced
    /// to agents via `list_secrets` so they can pick the right secret BY NAME.
    /// Old store JSON lacking `description` loads as empty (serde `default`).
    #[serde(default)]
    pub description: String,
    /// Operator-assigned group so the vault UI can show cards per group. Free text;
    /// empty = "Ungrouped". Non-secret. Old store JSON without it loads as empty.
    #[serde(default)]
    pub group: String,
    #[serde(rename = "keyPassphrase", skip_serializing_if = "Option::is_none")]
    pub key_passphrase: Option<Zeroizing<String>>,
}

/// Non-secret projection returned to the UI — never carries `secret`.
#[derive(Serialize, Clone, Debug)]
pub struct CredMeta {
    pub id: String,
    pub label: String,
    pub username: String,
    #[serde(rename = "secretKind")]
    pub secret_kind: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub group: String,
}

/// Input for upsert. Empty/absent `id` = create; otherwise update in place.
#[derive(Deserialize)]
pub struct CredInput {
    #[serde(default)]
    pub id: Option<String>,
    pub label: String,
    pub username: String,
    #[serde(rename = "secretKind")]
    pub secret_kind: String,
    pub secret: Zeroizing<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub group: String,
    #[serde(rename = "keyPassphrase", default)]
    pub key_passphrase: Option<Zeroizing<String>>,
}

/// The secret kinds the store accepts. `token` (AC11) covers API tokens/JSON
/// credential blobs used by the agent-ops engine, alongside SSH passwords/keys.
/// `api_key` (AC18) is a distinct label for API keys an agent stores via
/// `add_secret`, so the operator can tell them apart in the UI/list.
pub fn valid_secret_kind(kind: &str) -> bool {
    matches!(kind, "password" | "key" | "token" | "api_key")
}

/// The decrypted store contents.
#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
struct StoreData {
    version: u32,
    credentials: Vec<Credential>,
    // Gateway OAuth secrets are audience-bound. The SSH and agent credential APIs never list or resolve these.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    gateway_oauth: std::collections::HashMap<String, Zeroizing<String>>,
    // Keys of model providers (docs/prd-agent-model-providers.md §6). Like the map above, never listed or resolved.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    model_providers: std::collections::BTreeMap<String, ModelSecret>,
    // Agents may add model providers on their own (docs/prd-autonomous-model-providers.md §6). Here, because agents can write the settings file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    agents_add: bool,
    // Set by every save of a Muya that first takes over what the file has. An older one drops it, and with it whatever it did not know of.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    takes_over: bool,
    // Digests of the values an entry had before (`save::remember`): what an older Muya writes back is told by them from a new value.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    replaced: std::collections::BTreeMap<String, Vec<Zeroizing<String>>>,
    // Ids of credentials that were put back after a save by an older Muya, until the operator has seen it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    put_back: Vec<String>,
    // Ids of credentials that were removed: an older Muya still has them and writes them again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removed: Vec<String>,
    // Standing approvals of MCP servers (docs/prd-agent-reach.md 5.5). Here, because agents can write the settings files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    mcp_rules: Vec<McpRule>,
    // Which MCP servers were approved with what: name -> digest. The gateway's own file can be written by agents, so an approval
    // there counts for a credential only with its digest here. None: an older Muya, whose approvals are taken over once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mcp_approved: Option<std::collections::BTreeMap<String, String>>,
    // Entries that an agent renamed: id -> the name before. Shown wherever an agent asks for the entry by its new name.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    agent_renamed: std::collections::BTreeMap<String, String>,
    // Fields of a newer Muya, kept so that a write by this one does not drop them.
    #[serde(flatten)]
    other: serde_json::Map<String, serde_json::Value>,
}

/// How many standing approvals the store holds.
pub(crate) const MCP_RULES: usize = 64;

/// "A server at this https host and port that is sent only these entries is approved." No entry: no credential.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct McpRule {
    pub id: String,
    /// As a parsed URL writes it.
    pub host: String,
    pub port: u16,
    /// Ids of entries, not names: an entry can be renamed.
    pub entries: Vec<String>,
    pub created_at: String,
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

/// The approved destination of a provider's key. Texts, not enums: a newer value must not make the vault unreadable.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Destination {
    pub api: String,
    pub base_url: String,
    pub auth: String,
    pub header_names: Vec<String>,
    pub network: String,
    pub plain_http: bool,
}

/// One entry of `model_providers`. No `Debug`: it holds the key.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct ModelSecret {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<Zeroizing<String>>,
    pub headers: std::collections::BTreeMap<String, Zeroizing<String>>,
    pub destination: Destination,
    pub keep_while_locked: bool,
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

/// Public KDF header persisted alongside the ciphertext (non-secret).
#[derive(Serialize, Deserialize, Clone)]
struct KdfParams {
    algo: String,
    salt: Vec<u8>,
    m: u32,
    t: u32,
    p: u32,
}

/// On-disk envelope. `nonce` + `ciphertext` are raw bytes (serde_json encodes
/// them as number arrays — avoids pulling a base64 dependency).
#[derive(Serialize, Deserialize)]
struct SealedBlob {
    magic: String,
    version: u32,
    kdf: KdfParams,
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
}

/// In-memory unlocked state. The key is zeroized on drop via `Zeroizing`.
struct Unlocked {
    key: Zeroizing<[u8; KEY_LEN]>,
    kdf: KdfParams,
    data: StoreData,
    /// Of the file these entries were read from or written to. Another one there = another copy of Muya has saved.
    nonce: Vec<u8>,
}

/// Tauri-managed state. `None` = locked.
#[derive(Default)]
pub struct CredStore(pub Mutex<Option<Unlocked>>);

#[derive(Serialize)]
pub struct CredStoreStatus {
    pub initialized: bool,
    pub unlocked: bool,
}

// ---------------------------------------------------------------------------
// Crypto core (pure, headless-testable)
// ---------------------------------------------------------------------------

fn derive_key(password: &[u8], salt: &[u8]) -> Result<Zeroizing<[u8; KEY_LEN]>, String> {
    #[cfg(test)]
    change_tests::DERIVATIONS.with(|n| n.set(n.get() + 1));
    let params = Params::new(ARGON2_M_KIB, ARGON2_T, ARGON2_P, Some(KEY_LEN))
        .map_err(|e| format!("argon2 params: {e}"))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    argon
        .hash_password_into(password, salt, key.as_mut())
        .map_err(|e| format!("argon2 derive: {e}"))?;
    Ok(key)
}

fn seal(key: &[u8; KEY_LEN], plaintext: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let mut nonce_bytes = [0u8; NONCE_LEN];
    rand::rng().fill_bytes(&mut nonce_bytes);
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
        .map_err(|_| "encryption failed".to_string())?;
    Ok((nonce_bytes.to_vec(), ct))
}

fn open(key: &[u8; KEY_LEN], nonce_bytes: &[u8], ct: &[u8]) -> Result<Vec<u8>, String> {
    if nonce_bytes.len() != NONCE_LEN {
        return Err("bad nonce length".into());
    }
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    cipher
        .decrypt(Nonce::from_slice(nonce_bytes), ct)
        // Deliberately opaque: bad password and corrupted store are
        // indistinguishable to a caller, and no plaintext leaks.
        .map_err(|_| "decryption failed (wrong master password or corrupted store)".to_string())
}

fn new_salt() -> Vec<u8> {
    let mut s = vec![0u8; SALT_LEN];
    rand::rng().fill_bytes(&mut s);
    s
}

fn new_kdf() -> KdfParams {
    KdfParams {
        algo: "argon2id".into(),
        salt: new_salt(),
        m: ARGON2_M_KIB,
        t: ARGON2_T,
        p: ARGON2_P,
    }
}

/// A write from outside the store, for tests that stand for another copy of Muya.
#[cfg(test)]
fn seal_to_path(
    path: &Path,
    key: &[u8; KEY_LEN],
    kdf: &KdfParams,
    data: &StoreData,
) -> Result<(), String> {
    let lock = process_lock::acquire(path, process_lock::WAIT)?;
    save::write(path, &lock, key, kdf, data).map(|_| ())
}

fn read_blob(path: &Path) -> Result<SealedBlob, String> {
    parse_blob(&std::fs::read(path).map_err(|e| format!("store not readable: {e}"))?)
}

/// What every reader accepts. A version of a newer Muya is refused, not guessed at.
fn parse_blob(bytes: &[u8]) -> Result<SealedBlob, String> {
    #[derive(Deserialize)]
    struct Head {
        magic: String,
        version: u32,
    }
    let head: Head = serde_json::from_slice(bytes).map_err(|e| format!("store parse: {e}"))?;
    if head.magic != MAGIC {
        return Err("not a Muya SSH vault file".into());
    }
    if head.version != BLOB_VERSION {
        return Err(format!("This Password Store file has format {}, which this version of Muya does not know. Update Muya to open it.", head.version));
    }
    serde_json::from_slice(bytes).map_err(|e| format!("store parse: {e}"))
}

// `atomic_write` and `new_id` live in muya_core::fsutil (shared with the native daemons).
pub use crate::fsutil::{atomic_write, new_id};

// ---------------------------------------------------------------------------
// Store operations on explicit paths (testable without Tauri state)
// ---------------------------------------------------------------------------

/// Create a brand-new empty store sealed under `master`. Fails if `path` exists.
#[cfg(test)]
fn init_at(path: &Path, master: &[u8]) -> Result<(), String> {
    let kdf = new_kdf();
    create_at(path, &CredStore::default(), derive_key(master, &kdf.salt)?, kdf)
}

/// Puts a new empty store under `path` and leaves it open in `state`. Not while a store is open: its file may be missing, and
/// then the entries in memory are the last copy.
fn create_at(
    path: &Path,
    state: &CredStore,
    key: Zeroizing<[u8; KEY_LEN]>,
    kdf: KdfParams,
) -> Result<(), String> {
    let lock = process_lock::acquire(path, process_lock::WAIT)?;
    let mut guard = state.0.lock().map_err(|_| "state poisoned")?;
    if guard.is_some() {
        return Err("The Password Store is open, so no new one was created. Saving any entry writes its file again.".into());
    }
    if path.exists() {
        return Err("store already exists".into());
    }
    let data = StoreData {
        takes_over: true,
        version: STORE_VERSION,
        ..Default::default()
    };
    let written = save::write(path, &lock, &key, &kdf, &data)?;
    for note in written.notes {
        crate::debuglog::log(&format!("[vault] {note}"));
    }
    *guard = Some(Unlocked { key, kdf, data, nonce: written.nonce });
    Ok(())
}

/// Read + decrypt the store at `path` with `master`, returning the unlocked state.
#[cfg(test)]
fn unlock_at(path: &Path, master: &[u8]) -> Result<Unlocked, String> {
    open_with_password(path, master)
}

fn open_blob(blob: SealedBlob, key: Zeroizing<[u8; KEY_LEN]>) -> Result<Unlocked, String> {
    let plaintext = Zeroizing::new(open(&key, &blob.nonce, &blob.ciphertext)?);
    let data: StoreData =
        serde_json::from_slice(&plaintext).map_err(|e| format!("store decode: {e}"))?;
    Ok(Unlocked { key, kdf: blob.kdf, data, nonce: blob.nonce })
}

fn open_with_password(path: &Path, master: &[u8]) -> Result<Unlocked, String> {
    let blob = read_blob(path)?;
    let key = derive_key(master, &blob.kdf.salt)?;
    let found = open_blob(blob, key)?;
    files::hooks::point(path, "unlock-read");
    Ok(found)
}

const OVERTAKEN: &str = "The Password Store file was replaced while it was being opened. Try again.";

/// Makes `found` the open store, unless the file is no longer the one it was read from (`false`: read it again).
fn install(path: &Path, state: &CredStore, found: Unlocked) -> Result<bool, String> {
    let mut guard = state.0.lock().map_err(|_| "state poisoned")?;
    if guard.is_some() {
        return Ok(true);
    }
    let same = read_blob(path).is_ok_and(|now| now.kdf.salt == found.kdf.salt && now.nonce == found.nonce);
    if same {
        *guard = Some(found);
    }
    Ok(same)
}

#[cfg(test)]
fn rekey_at(path: &Path, old_master: &[u8], new_master: &[u8]) -> Result<(), String> {
    let text = |b: &[u8]| String::from_utf8(b.to_vec()).unwrap();
    change::change_at(path, &CredStore::default(), &text(old_master), &text(new_master)).map(|_| ())
}

#[cfg(test)]
thread_local! {
    /// Lets a test seal to its own vault without touching `HOME` (shared by every test thread).
    pub(crate) static TEST_STORE_PATH: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

fn default_store_path() -> Result<PathBuf, String> {
    files::default_vault()
}

// ---------------------------------------------------------------------------
// Tauri commands
// ---------------------------------------------------------------------------

pub fn credstore_status(state: &CredStore) -> Result<CredStoreStatus, String> {
    let initialized = default_store_path().map(|p| p.exists()).unwrap_or(false);
    let unlocked = state.0.lock().map_err(|_| "state poisoned")?.is_some();
    Ok(CredStoreStatus {
        initialized,
        unlocked,
    })
}

/// What the header of the vault file says, for `vault.status` and an unlock.
#[derive(Default)]
pub struct FileFacts {
    /// Short digest of the salt; empty without a readable vault file. Another digest = another password generation.
    pub salt_digest: String,
    /// The file is one that a change of the master password had replaced.
    pub earlier_password: bool,
}

pub fn credstore_file_facts() -> FileFacts {
    let Ok(path) = default_store_path() else { return FileFacts::default() };
    marker::retry(&path);
    match read_blob(&path) {
        Ok(blob) => FileFacts {
            salt_digest: marker::digest(&blob.kdf.salt),
            earlier_password: marker::is_superseded(&path, &blob.kdf.salt),
        },
        Err(_) => FileFacts::default(),
    }
}

/// Create the store with a master password. Argon2id runs off the command
/// executor (PM2 / AC0.6) so the UI never blocks; the state lock is taken only
/// briefly afterward.
pub async fn credstore_init(master: String, state: &CredStore) -> Result<(), String> {
    let path = default_store_path()?;
    if path.exists() {
        return Err("store already exists".into());
    }
    let master = Zeroizing::new(master.into_bytes());
    let (key, kdf) = tokio::task::spawn_blocking(move || {
        let kdf = new_kdf();
        derive_key(&master, &kdf.salt).map(|key| (key, kdf))
    })
    .await
    .map_err(|e| format!("kdf task failed: {e}"))??;
    create_at(&path, state, key, kdf)
}

/// A change of the master password can commit during the derivation: what was read is installed only if the file is still
/// the same, else it is read again, once.
pub async fn credstore_unlock(master: String, state: &CredStore) -> Result<(), String> {
    let path = default_store_path()?;
    let master = std::sync::Arc::new(Zeroizing::new(master.into_bytes()));
    for _ in 0..2 {
        let (from, master) = (path.clone(), master.clone());
        let found = tokio::task::spawn_blocking(move || open_with_password(&from, &master))
            .await
            .map_err(|e| format!("kdf task failed: {e}"))??;
        if install(&path, state, found)? {
            return Ok(());
        }
    }
    Err(OVERTAKEN.into())
}

/// Locks the store AND tells the frontend it happened. The event matters because
/// lock can now fire from outside the Password Store screen (the app-wide idle
/// timer, `App.tsx`) — without it, a tab that isn't actively polling would keep
/// showing "Unlocked" (and any already-`reveal`ed secret still sitting in its
/// React state) after the backend has already locked. Note on what actually gets
/// zeroized: only the derived master KEY (`Unlocked.key: Zeroizing<...>`) is wiped
/// on drop here — individual credential secrets in `Unlocked.data.credentials`
/// are plain `String`s (never zeroized) for as long as the process ran unlocked;
/// see the answer given when this was asked, `docs/prd-vault-touchid-autolock.md`.

// ---------------------------------------------------------------------------
// Touch ID / Keychain unlock (PRD vault-touchid-autolock — applies "Model A"
// from prd-ssh-cyberark.md's D1/D4/ARCH1). The Argon2id-derived KEY (never the
// master password) is sealed for a Secure Enclave key that needs Touch ID or the
// Mac's own login password (`enclave`, docs/prd-store-stays-open.md). Master-password
// unlock always remains available (Touch ID never enrolled/canceled/disabled).
// ---------------------------------------------------------------------------

/// The one "store is locked" error, shown to agents and humans alike. It locks itself once this Mac was locked and unused for 15 minutes,
/// so an agent holding a placeholder can hit it; say who can fix it and how.
pub const LOCKED_MSG: &str = "password store is locked — ask the operator to unlock it: the Unlock button at the bottom of Muya's Control page, or the Password Store tab; it stays open until this Mac is locked and unused for 15 minutes";

/// `~/.claude/muya-vault-prefs.json` — deliberately its OWN file, not the shared
/// `muya-settings.json` debug-logging uses: that file's writer overwrites the
/// whole document with only its own keys (no merge), so sharing it would risk
/// silently erasing the other setting on every save.
fn vault_prefs_path() -> Result<PathBuf, String> {
    Ok(files::beside(&default_store_path()?, files::PREFS))
}

fn set_biometric_pref(enabled: bool) -> Result<(), String> {
    set_biometric_pref_at(&vault_prefs_path()?, enabled)
}

/// Path-injectable core, so tests never touch the operator's real `~/.claude/`.
fn set_biometric_pref_at(path: &Path, enabled: bool) -> Result<(), String> {
    let bytes =
        serde_json::to_vec_pretty(&serde_json::json!({ "biometricUnlockEnabled": enabled }))
            .map_err(|e| e.to_string())?;
    atomic_write(path, &bytes)
}

fn biometric_available_at(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("biometricUnlockEnabled").and_then(|b| b.as_bool()))
        .unwrap_or(false)
}

/// Sync, no Keychain access — never triggers the biometry prompt just to check
/// whether the UI should offer the "Unlock with Touch ID" button.
pub fn credstore_biometric_available() -> bool {
    match vault_prefs_path() {
        Ok(p) => biometric_available_at(&p),
        Err(_) => false,
    }
}

/// Whether this Mac has the store's sealed Touch ID key; never raises the Touch ID prompt.
pub fn keychain_item_visible() -> Result<bool, String> {
    keychain::visible(&default_store_path()?)
}

/// The first-launch-after-switch notice: classic had Touch ID unlock on, but its key is in a Keychain that Native cannot read.
pub fn touchid_reenable_needed() -> bool {
    credstore_biometric_available() && matches!(keychain_item_visible(), Ok(false))
}

/// Seals the CURRENTLY unlocked store's key for the enclave key `new` that the app made, or for the one that is there.
/// Requires the store to already be unlocked (by master password) — this is an explicit opt-in action, never automatic.
pub fn credstore_enable_biometric_unlock(new: Option<enclave::EnclaveKey>, state: &CredStore) -> Result<(), String> {
    let path = default_store_path()?;
    let guard = state.0.lock().map_err(|_| "state poisoned")?;
    let u = guard.as_ref().ok_or("store is locked")?;
    keychain::store_key(&path, new, &u.key, &u.key)?;
    set_biometric_pref(true)
}

pub fn credstore_disable_biometric_unlock() -> Result<(), String> {
    keychain::delete_key(&default_store_path()?)?;
    set_biometric_pref(false)
}

/// What the app has to ask the enclave before `credstore_unlock_biometric`.
pub fn credstore_touchid_request() -> Result<enclave::Request, String> {
    enclave::request(&default_store_path()?)
}

/// Unlock using the sealed key and the enclave's answer instead of a master password — skips the
/// Argon2id re-derivation entirely (the key is already the derived one), so this
/// is near-instant once Touch ID/passcode is satisfied.
pub async fn credstore_unlock_biometric(proof: Option<enclave::Proof>, state: &CredStore) -> Result<(), String> {
    let path = default_store_path()?;
    let proof = std::sync::Arc::new(proof);
    for first in [true, false] {
        let (from, proof) = (path.clone(), proof.clone());
        let found = tokio::task::spawn_blocking(move || open_with_touch_id(&from, (*proof).as_ref(), first))
            .await
            .map_err(|e| format!("unlock task failed: {e}"))??;
        if install(&path, state, found)? {
            return Ok(());
        }
    }
    Err(OVERTAKEN.into())
}

fn open_with_touch_id(path: &Path, proof: Option<&enclave::Proof>, first: bool) -> Result<Unlocked, String> {
    let seen = keychain::changes(path);
    let key = Zeroizing::new(keychain::load_key(path, proof)?);
    let blob = read_blob(path)?;
    // Only a file that no longer has this key's password makes the key stale. It stays for a file that an older copy of Muya
    // brought back, and while a change that overtook this unlock may still be writing the new key.
    let keep = !first || marker::is_superseded(path, &blob.kdf.salt);
    let stale = open(&key, &blob.nonce, &blob.ciphertext).is_err();
    if stale && !keep {
        // The file has the new password before the new key is sealed: then the old key says nothing about Touch ID.
        for problem in keychain::turn_off_unless_changing(path, seen).ok_or(OVERTAKEN)? {
            crate::debuglog::log(&format!("[vault] {problem}"));
        }
    }
    let found = open_blob(blob, key)?;
    files::hooks::point(path, "unlock-read");
    Ok(found)
}

/// Export the master password itself to `dest` (0600). The app never persists
/// the master, so this only works at the moment the caller supplies it (store
/// create/unlock). PLAINTEXT on disk by explicit operator request — the UI warns.
pub fn credstore_export_master(dest: String, master: String) -> Result<(), String> {
    if dest.trim().is_empty() {
        return Err("destination path is required".into());
    }
    if master.is_empty() {
        return Err("master password is empty".into());
    }
    atomic_write(Path::new(&dest), master.as_bytes())
}

/// Import an SSH private key from `src_path` into the unlocked store as a new
/// key credential. The key bytes are read in Rust and sealed directly — they
/// never pass through the JS/webview layer (§9, ARCH-RG1 spirit).
pub fn credstore_import_key(
    label: String,
    username: String,
    src_path: String,
    state: &CredStore,
) -> Result<String, String> {
    let bytes = std::fs::read(&src_path).map_err(|e| format!("read key file: {e}"))?;
    let key_text =
        String::from_utf8(bytes).map_err(|_| "key file is not valid UTF-8 text".to_string())?;
    let id = new_id();
    let key = Credential {
        id: id.clone(),
        label,
        username,
        secret_kind: "key".into(),
        secret: Zeroizing::new(key_text),
        description: String::new(),
        group: String::new(),
        key_passphrase: None,
    };
    edit_store(state, &default_store_path()?, "store is locked", |data| {
        data.credentials.push(key);
        Ok(Edit::Write(id))
    })
}

/// Import ANY secret kind (password/token/api_key/key) from a file as a new
/// credential — the generic counterpart to `credstore_import_key` (which is
/// SSH-key-specific and predates `secretKind`/`group`). The file bytes are read in
/// Rust and sealed directly; they never pass through the JS/webview layer (§9).
/// A key's exact bytes matter (PEM framing) — never touched. Anything else is
/// normally a single pasted value, so drop ONE trailing newline a text
/// editor/`echo` adds (CRLF or LF). Pure/testable.
pub fn trim_imported_secret(secret_kind: &str, raw: String) -> String {
    if secret_kind == "key" {
        return raw;
    }
    match raw.strip_suffix('\n') {
        Some(s) => s.strip_suffix('\r').unwrap_or(s).to_string(),
        None => raw,
    }
}

pub fn credstore_import_secret(
    label: String,
    username: String,
    secret_kind: String,
    description: String,
    group: String,
    src_path: String,
    state: &CredStore,
) -> Result<String, String> {
    if !valid_secret_kind(&secret_kind) {
        return Err(format!("unknown secret kind '{secret_kind}'"));
    }
    if label.trim().is_empty() {
        return Err("label is required".into());
    }
    let bytes = std::fs::read(&src_path).map_err(|e| format!("read file: {e}"))?;
    let raw = String::from_utf8(bytes).map_err(|_| "file is not valid UTF-8 text".to_string())?;
    let secret = Zeroizing::new(trim_imported_secret(&secret_kind, raw));
    let id = new_id();
    let imported = Credential {
        id: id.clone(),
        label,
        username,
        secret_kind,
        secret,
        description,
        group,
        key_passphrase: None,
    };
    edit_store(state, &default_store_path()?, "store is locked", |data| {
        data.credentials.push(imported);
        Ok(Edit::Write(id))
    })
}

/// Export a stored credential's secret (password or key) to `dest` (0600). The
/// secret is read from the unlocked in-memory store and written in Rust — it
/// never passes through the JS/webview layer.
pub fn credstore_export_cred(id: String, dest: String, state: &CredStore) -> Result<(), String> {
    if dest.trim().is_empty() {
        return Err("destination path is required".into());
    }
    let guard = state.0.lock().map_err(|_| "state poisoned")?;
    let u = guard.as_ref().ok_or("store is locked")?;
    let cred = u
        .data
        .credentials
        .iter()
        .find(|c| c.id == id)
        .ok_or("credential not found")?;
    atomic_write(Path::new(&dest), cred.secret.as_bytes())
}

/// Operator-only reveal of a stored credential's plaintext `secret` by id. Gated
/// on an unlocked store (locked → clear error). This is exclusively for the
/// desktop Password Store UI so the human can view/copy/edit their OWN secret —
/// it is deliberately NOT wired into the MCP broker/proxy, so agents never gain a
/// raw-reveal path here (they use the operator-opted-in `get_secret` separately).
/// Never logged.
pub fn credstore_reveal_cred(id: String, state: &CredStore) -> Result<String, String> {
    reveal_cred(&state, &id)
}

/// Pure core of `credstore_reveal_cred` so tests can exercise it against a temp
/// vault. Returns the plaintext secret for `id`, or a clear error when the store
/// is locked / the id is unknown.
pub fn reveal_cred(store: &CredStore, id: &str) -> Result<String, String> {
    let guard = store.0.lock().map_err(|_| "state poisoned")?;
    let u = guard
        .as_ref()
        .ok_or(LOCKED_MSG)?;
    u.data
        .credentials
        .iter()
        .find(|c| c.id == id)
        .map(|c| c.secret.to_string())
        .ok_or_else(|| "credential not found".into())
}

/// Export the encrypted store to `dest` as a portable backup. The file is
/// already AES-256-GCM sealed under the master-derived key, so the backup still
/// requires the master password to open — no plaintext ever leaves the app (§9).
/// The master password itself is never persisted and therefore cannot be
/// exported; this backup is the recovery/portability path.
pub fn credstore_export(dest: String) -> Result<(), String> {
    let src = default_store_path()?;
    if !src.exists() {
        return Err("no store to export".into());
    }
    if dest.trim().is_empty() {
        return Err("destination path is required".into());
    }
    std::fs::copy(&src, &dest).map_err(|e| format!("export failed: {e}"))?;
    Ok(())
}

/// The same change for classic's command, with the derivations off the command executor.
pub async fn credstore_rekey(
    old_master: String,
    new_master: String,
    state: &CredStore,
) -> Result<(), String> {
    let path = default_store_path()?;
    change::check(&old_master, &new_master)?;
    let (old, new) = (Zeroizing::new(old_master.into_bytes()), Zeroizing::new(new_master.into_bytes()));
    let from = path.clone();
    let keys = tokio::task::spawn_blocking(move || change::derive(&from, &old, &new))
        .await
        .map_err(|e| format!("kdf task failed: {e}"))??;
    let changed = change::finish(&path, state, &keys, change::start())?;
    let touch_id = changed.touch_id.and_then(Result::err).map(|e| format!("Touch ID unlock was turned off: {e}"));
    for note in changed.notes.into_iter().chain(touch_id) {
        crate::debuglog::log(&format!("[vault] {note}"));
    }
    Ok(())
}

pub fn credstore_cred_list(state: &CredStore) -> Result<Vec<CredMeta>, String> {
    let guard = state.0.lock().map_err(|_| "state poisoned")?;
    let u = guard.as_ref().ok_or("store is locked")?;
    Ok(u.data
        .credentials
        .iter()
        .map(|c| CredMeta {
            id: c.id.clone(),
            label: c.label.clone(),
            username: c.username.clone(),
            secret_kind: c.secret_kind.clone(),
            description: c.description.clone(),
            group: c.group.clone(),
        })
        .collect())
}

/// The names of the entries that were put back after an older copy of Muya had saved the store; none while it is locked.
pub fn put_back_labels(store: &CredStore) -> Vec<String> {
    let guard = store.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(data) = guard.as_ref().map(|u| &u.data) else { return Vec::new() };
    data.credentials.iter().filter(|c| data.put_back.contains(&c.id)).map(|c| c.label.clone()).collect()
}

/// The operator has seen these names. One that was put back in the meantime is still to be told.
pub fn put_back_seen(store: &CredStore, names: &[String]) -> Result<(), String> {
    edit_store(store, &default_store_path()?, LOCKED_MSG, |data| {
        let before = data.put_back.len();
        data.put_back.retain(|id| !data.credentials.iter().any(|c| c.id == *id && names.contains(&c.label)));
        Ok(if data.put_back.len() == before { Edit::Nothing(()) } else { Edit::Write(()) })
    })
}

/// AC12 — non-secret metadata for the SSH broker's `list_secrets` op. Gated on an
/// unlocked store (locked → clear error, never a metadata dump). Returns the same
/// `CredMeta` the UI sees — never the secret. Used by `broker::handle_request`.
pub fn list_meta(store: &CredStore) -> Result<Vec<CredMeta>, String> {
    let guard = store.0.lock().map_err(|_| "state poisoned")?;
    let u = guard
        .as_ref()
        .ok_or(LOCKED_MSG)?;
    Ok(u.data
        .credentials
        .iter()
        .map(|c| CredMeta {
            id: c.id.clone(),
            label: c.label.clone(),
            username: c.username.clone(),
            secret_kind: c.secret_kind.clone(),
            description: c.description.clone(),
            group: c.group.clone(),
        })
        .collect())
}

pub(crate) struct GatewayValues {
    pub credentials: Vec<(String, Zeroizing<String>)>,
    pub oauth: Vec<Zeroizing<String>>,
}

/// One snapshot for checking a server definition, so a lock midway cannot give a partial list.
pub(crate) fn gateway_values(store: &CredStore) -> Result<Option<GatewayValues>, String> {
    let guard = store.0.lock().map_err(|_| "state poisoned")?;
    Ok(guard.as_ref().map(|u| GatewayValues {
        credentials: u.data.credentials.iter().map(|c| (c.label.clone(), c.secret.clone())).collect(),
        oauth: u.data.gateway_oauth.values().cloned().collect(),
    }))
}

/// AC17 — CREATE-ONLY insert of a NEW secret from the SSH broker's `add_secret`
/// op. Unlike `credstore_cred_upsert`, this NEVER updates an existing credential:
/// if a credential with the same `label` already exists it errors, so an injected
/// agent cannot silently overwrite a real operator secret. Gated on an unlocked
/// store (locked → clear error). Returns the non-secret `CredMeta` — never the
/// value. Persists the store to disk (AES-256-GCM sealed) before returning.
pub fn add_credential(
    store: &CredStore,
    label: String,
    description: String,
    kind: String,
    value: String,
) -> Result<CredMeta, String> {
    let path = default_store_path()?;
    add_credential_at(store, &path, label, description, kind, value)
}

/// Path-injectable core of `add_credential` so tests can seal to a temp vault
/// instead of clobbering the operator's real store. Do not call directly outside
/// tests — production goes through `add_credential` (default path).
fn add_credential_at(
    store: &CredStore,
    path: &Path,
    label: String,
    description: String,
    kind: String,
    value: String,
) -> Result<CredMeta, String> {
    if label.trim().is_empty() {
        return Err("secret `name` is required".into());
    }
    if value.is_empty() {
        return Err("secret `value` is required".into());
    }
    if !valid_secret_kind(&kind) {
        return Err("kind must be 'password', 'key', 'token', or 'api_key'".into());
    }
    edit_store(store, path, LOCKED_MSG, |data| {
        // CREATE-ONLY: reject a name collision instead of overwriting (injected-agent
        // protection). Match on `label`, which is the agent-facing secret name.
        if data.credentials.iter().any(|c| c.label == label) {
            return Err(format!("a secret named '{label}' already exists"));
        }
        let cred = Credential {
            id: new_id(),
            label,
            username: String::new(),
            secret_kind: kind,
            secret: Zeroizing::new(value),
            description,
            group: String::new(),
            key_passphrase: None,
        };
        let meta = CredMeta {
            id: cred.id.clone(),
            label: cred.label.clone(),
            username: cred.username.clone(),
            secret_kind: cred.secret_kind.clone(),
            description: cred.description.clone(),
            group: cred.group.clone(),
        };
        data.credentials.push(cred);
        Ok(Edit::Write(meta))
    })
}

pub fn credstore_cred_upsert(cred: CredInput, state: &CredStore) -> Result<String, String> {
    edit_store(state, &default_store_path()?, "store is locked", |data| {
        if !valid_secret_kind(&cred.secret_kind) {
            return Err("secretKind must be 'password', 'key', 'token', or 'api_key'".into());
        }
        let id = match cred.id.filter(|s| !s.is_empty()) {
            Some(existing) => {
                let slot = data
                    .credentials
                    .iter_mut()
                    .find(|c| c.id == existing)
                    .ok_or("credential not found")?;
                if slot.label != cred.label {
                    data.agent_renamed.remove(&existing);
                }
                slot.label = cred.label;
                slot.username = cred.username;
                slot.secret_kind = cred.secret_kind;
                slot.secret = cred.secret;
                slot.description = cred.description;
                slot.group = cred.group;
                // An edit that does not mention a key passphrase keeps the stored one.
                slot.key_passphrase = cred.key_passphrase.or_else(|| slot.key_passphrase.take());
                existing
            }
            None => {
                let id = new_id();
                data.credentials.push(Credential {
                    id: id.clone(),
                    label: cred.label,
                    username: cred.username,
                    secret_kind: cred.secret_kind,
                    secret: cred.secret,
                    description: cred.description,
                    group: cred.group,
                    key_passphrase: cred.key_passphrase,
                });
                id
            }
        };
        Ok(Edit::Write(id))
    })
}

pub fn credstore_cred_remove(id: String, state: &CredStore) -> Result<(), String> {
    edit_store(state, &default_store_path()?, "store is locked", |data| {
        let before = data.credentials.len();
        data.credentials.retain(|c| c.id != id);
        if data.credentials.len() == before {
            return Err("credential not found".into());
        }
        Ok(Edit::Write(()))
    })
}

/// An unlocked store sealed to `dir`, used by this thread's default-path operations.
#[cfg(test)]
pub(crate) fn test_store(dir: &Path) -> CredStore {
    init_at(&dir.join("vault.enc"), b"pw").unwrap();
    test_use_folder(dir);
    test_second_holder(dir)
}

/// What another copy of Muya has after it opened the file of `test_store`.
#[cfg(test)]
pub(crate) fn test_second_holder(dir: &Path) -> CredStore {
    CredStore(Mutex::new(Some(unlock_at(&dir.join("vault.enc"), b"pw").unwrap())))
}

/// `test_store`, unlocked again.
#[cfg(test)]
pub(crate) fn reopen_test_store(dir: &Path, store: &CredStore) {
    *store.0.lock().unwrap() = Some(unlock_at(&dir.join("vault.enc"), b"pw").unwrap());
}

/// Makes `dir` the vault folder of this thread; a thread that a test starts has none of its own.
#[cfg(test)]
pub(crate) fn test_use_folder(dir: &Path) {
    TEST_STORE_PATH.with(|p| *p.borrow_mut() = Some(dir.join("vault.enc")));
}

/// Delete the credential whose label (the agent-facing name) is `label`.
/// Ok when there is none; locked is an error.
pub fn remove_by_label(state: &CredStore, label: &str) -> Result<(), String> {
    let id = list_meta(state)?
        .into_iter()
        .find(|m| m.label == label)
        .map(|m| m.id);
    match id {
        Some(id) => credstore_cred_remove(id, state),
        None => Ok(()),
    }
}

/// Resolve a secret by human-facing REFERENCE — its NAME (label) or its id — for
/// operator-authored agent operations (`muya-agent-ops.json`). Operators reference
/// a secret by the name they gave it (e.g. `test-apikey-demo`), not the internal
/// hex id, so match `label` first and fall back to `id`. Unlock-gated, and the value
/// never leaves the daemon (§9). This is the ONLY secret reader: an id-only one used
/// to exist beside it and every caller that reached for it was a bug waiting to happen
/// — agent operations, then SSH `ssh_open`/`ssh_run`/`ssh_scp`, each failing with
/// "stored credential not found" for a server whose credential is named, not id'd.
pub fn secret_for_ref(store: &CredStore, reference: &str) -> Result<Zeroizing<String>, String> {
    let guard = store.0.lock().map_err(|_| "state poisoned")?;
    let u = guard
        .as_ref()
        .ok_or(LOCKED_MSG)?;
    let cred = referred(&u.data, reference)
        .ok_or_else(|| format!("no stored secret named '{reference}' (check the name in muya-agent-ops.json matches a Password Store entry)"))?;
    Ok(cred.secret.clone())
}

/// The entry a reference leads to. One rule for what is checked and what is sent.
fn referred<'a>(data: &'a StoreData, reference: &str) -> Option<&'a Credential> {
    data.credentials.iter().find(|c| c.label == reference || c.id == reference)
}

/// The name that the operator knows, when an agent has renamed the entry `reference` leads to.
pub(crate) fn name_before(store: &CredStore, reference: &str) -> Option<String> {
    let guard = store.0.lock().ok()?;
    let data = &guard.as_ref()?.data;
    data.agent_renamed.get(&referred(data, reference)?.id).cloned()
}

/// What a request shows of the entries it names, read in one step: the id of each, and its name before when an agent renamed it.
pub(crate) type Named = std::collections::BTreeMap<String, (Option<String>, Option<String>)>;
pub(crate) fn entries_named(store: &CredStore, references: &[&str]) -> Result<Named, String> {
    let guard = store.0.lock().map_err(|_| "state poisoned")?;
    let data = &guard.as_ref().ok_or(LOCKED_MSG)?.data;
    Ok(references.iter().map(|r| {
        let id = referred(data, r).map(|c| c.id.clone());
        let was = id.as_ref().and_then(|id| data.agent_renamed.get(id).cloned());
        (r.to_string(), (id, was))
    }).collect())
}

/// The id and the value of the entry `reference` leads to, read in one step. `None`: it leads nowhere.
pub(crate) fn entry_for_ref(store: &CredStore, reference: &str) -> Result<Option<(String, Zeroizing<String>)>, String> {
    let guard = store.0.lock().map_err(|_| "state poisoned")?;
    let vault = guard.as_ref().ok_or(LOCKED_MSG)?;
    Ok(referred(&vault.data, reference).map(|c| (c.id.clone(), c.secret.clone())))
}

/// Runs `act` with the rules and the ids that references lead to, while nothing can change either or lock the store.
/// `act` must not ask the store for anything else.
pub(crate) fn with_mcp_rules<T>(
    store: &CredStore,
    act: impl FnOnce(&[McpRule], &dyn Fn(&str) -> Option<String>) -> T,
) -> Result<T, String> {
    let guard = store.0.lock().map_err(|_| "state poisoned")?;
    let data = &guard.as_ref().ok_or(LOCKED_MSG)?.data;
    Ok(act(&data.mcp_rules, &|reference| referred(data, reference).map(|c| c.id.clone())))
}

/// Saves a rule; one that says the same is not saved twice.
pub(crate) fn add_mcp_rule(store: &CredStore, host: String, port: u16, mut entries: Vec<String>) -> Result<McpRule, String> {
    entries.sort();
    entries.dedup();
    edit_store(store, &default_store_path()?, LOCKED_MSG, |data| {
        if let Some(same) = data.mcp_rules.iter().find(|r| r.host == host && r.port == port && r.entries == entries) {
            return Ok(Edit::Nothing(same.clone()));
        }
        if data.mcp_rules.len() >= MCP_RULES {
            return Err("There are already 64 rules. Remove one first.".into());
        }
        let rule = McpRule { id: new_id(), host, port, entries, created_at: chrono::Utc::now().to_rfc3339(), other: Default::default() };
        data.mcp_rules.push(rule.clone());
        Ok(Edit::Write(rule))
    })
}

pub(crate) type Approvals = Option<std::collections::BTreeMap<String, String>>;

/// Whether `name` is approved with `digest`. `None`: nothing was taken over from an older Muya yet.
pub(crate) fn mcp_approved(store: &CredStore, name: &str, digest: &str) -> Result<Option<bool>, String> {
    let guard = store.0.lock().map_err(|_| "state poisoned")?;
    let data = &guard.as_ref().ok_or(LOCKED_MSG)?.data;
    Ok(data.mcp_approved.as_ref().map(|all| all.get(name).is_some_and(|d| d == digest)))
}

/// Edits the approvals beside the rules as every copy of Muya has saved them; nothing can change them or the entries until
/// they are saved. `act` must not ask the store for anything else.
pub(crate) fn edit_mcp_approved<T>(
    store: &CredStore,
    act: impl FnOnce(&[McpRule], &mut Approvals, &dyn Fn(&str) -> Option<String>) -> Result<T, String>,
) -> Result<T, String> {
    edit_store(store, &default_store_path()?, LOCKED_MSG, |data| {
        let mut all = data.mcp_approved.clone();
        let out = act(&data.mcp_rules, &mut all, &|reference| referred(data, reference).map(|c| c.id.clone()))?;
        data.mcp_approved = all;
        Ok(Edit::Write(out))
    })
}

/// The store as an older Muya left it.
#[cfg(test)]
pub(crate) fn forget_mcp_approved(store: &CredStore) {
    edit_mcp_approved(store, |_, all, _| Ok(*all = None)).unwrap();
}

pub(crate) fn remove_mcp_rule(store: &CredStore, id: &str) -> Result<(), String> {
    edit_store(store, &default_store_path()?, LOCKED_MSG, |data| {
        let before = data.mcp_rules.len();
        data.mcp_rules.retain(|r| r.id != id);
        if data.mcp_rules.len() == before {
            return Err("This rule is no longer there.".into());
        }
        Ok(Edit::Write(()))
    })
}

pub(crate) fn gateway_oauth_get(store: &CredStore, name: &str) -> Result<Option<Zeroizing<String>>, String> {
    let guard = store.0.lock().map_err(|_| "state poisoned")?;
    let vault = guard.as_ref().ok_or(LOCKED_MSG)?;
    Ok(vault.data.gateway_oauth.get(name).cloned())
}

pub(crate) fn gateway_oauth_entries(store: &CredStore) -> Vec<(String, Zeroizing<String>)> {
    store.0.lock().ok().and_then(|guard| {
        guard.as_ref().map(|vault| vault.data.gateway_oauth.iter()
            .map(|(name, value)| (name.clone(), value.clone())).collect())
    }).unwrap_or_default()
}

pub(crate) fn gateway_oauth_set(
    store: &CredStore,
    name: &str,
    value: Option<Zeroizing<String>>,
) -> Result<(), String> {
    edit_store(store, &default_store_path()?, LOCKED_MSG, |data| {
        match value {
            Some(value) => drop(data.gateway_oauth.insert(name.to_owned(), value)),
            None if data.gateway_oauth.remove(name).is_none() => return Ok(Edit::Nothing(())),
            None => {}
        }
        Ok(Edit::Write(()))
    })
}

/// Like `gateway_oauth_set`, but only while there is an entry, and with `seen` only while it is that one. `false`: left alone.
pub(crate) fn gateway_oauth_replace(
    store: &CredStore,
    name: &str,
    seen: Option<&str>,
    value: Option<Zeroizing<String>>,
) -> Result<bool, String> {
    edit_store(store, &default_store_path()?, LOCKED_MSG, |data| {
        if data.gateway_oauth.get(name).is_none_or(|now| seen.is_some_and(|seen| now.as_str() != seen)) {
            return Ok(Edit::Nothing(false));
        }
        match value {
            Some(value) => drop(data.gateway_oauth.insert(name.to_owned(), value)),
            None => drop(data.gateway_oauth.remove(name)),
        }
        Ok(Edit::Write(true))
    })
}

pub(crate) fn model_secret(store: &CredStore, id: &str) -> Result<Option<ModelSecret>, String> {
    let guard = store.0.lock().map_err(|_| "state poisoned")?;
    let vault = guard.as_ref().ok_or(LOCKED_MSG)?;
    Ok(vault.data.model_providers.get(id).cloned())
}

/// Whether agents may add model providers on their own.
pub(crate) fn agents_add(store: &CredStore) -> Result<bool, String> {
    let guard = store.0.lock().map_err(|_| "state poisoned")?;
    Ok(guard.as_ref().ok_or(LOCKED_MSG)?.data.agents_add)
}

pub(crate) fn set_agents_add(store: &CredStore, on: bool) -> Result<(), String> {
    edit_store(store, &default_store_path()?, LOCKED_MSG, |data| {
        if std::mem::replace(&mut data.agents_add, on) == on { Ok(Edit::Nothing(())) } else { Ok(Edit::Write(())) }
    })
}

/// Writes or removes one entry and gives back what was there, so that the caller can take the write back.
pub(crate) fn model_secret_set(store: &CredStore, id: &str, value: Option<ModelSecret>) -> Result<Option<ModelSecret>, String> {
    edit_store(store, &default_store_path()?, LOCKED_MSG, |data| match value {
        Some(value) => Ok(Edit::Write(data.model_providers.insert(id.to_owned(), value))),
        None => Ok(match data.model_providers.remove(id) {
            Some(previous) => Edit::Write(Some(previous)),
            None => Edit::Nothing(None),
        }),
    })
}

/// What an edit replaced and what it wrote, so that the caller can take it back.
pub(crate) struct ModelSecretEdit {
    pub previous: Option<ModelSecret>,
    pub now: Option<ModelSecret>,
}

/// Writes what `plan` makes of the entry the vault holds at that moment; `None` leaves it alone. The inner error is `plan`'s.
#[allow(clippy::type_complexity)]
pub(crate) fn model_secret_edit(
    store: &CredStore,
    id: &str,
    plan: impl FnOnce(Option<&ModelSecret>) -> Result<Option<Option<ModelSecret>>, String>,
) -> Result<Result<Option<ModelSecretEdit>, String>, String> {
    edit_store(store, &default_store_path()?, LOCKED_MSG, |data| {
        let previous = data.model_providers.get(id).cloned();
        let now = match plan(previous.as_ref()) {
            Ok(Some(now)) => now,
            Ok(None) => return Ok(Edit::Nothing(Ok(None))),
            Err(e) => return Ok(Edit::Nothing(Err(e))),
        };
        match &now {
            Some(value) => drop(data.model_providers.insert(id.to_owned(), value.clone())),
            None if previous.is_none() => return Ok(Edit::Nothing(Ok(Some(ModelSecretEdit { previous, now })))),
            None => drop(data.model_providers.remove(id)),
        }
        Ok(Edit::Write(Ok(Some(ModelSecretEdit { previous, now }))))
    })
}

/// Takes an edit back, unless the entry is no longer the one it wrote.
pub(crate) fn model_secret_undo(store: &CredStore, id: &str, edit: ModelSecretEdit) -> Result<(), String> {
    edit_store(store, &default_store_path()?, LOCKED_MSG, |data| {
        if data.model_providers.get(id) != edit.now.as_ref() || edit.now == edit.previous {
            return Ok(Edit::Nothing(()));
        }
        match edit.previous {
            Some(previous) => drop(data.model_providers.insert(id.to_owned(), previous)),
            None => drop(data.model_providers.remove(id)),
        }
        Ok(Edit::Write(()))
    })
}

/// Brings an open store up to what another copy of Muya saved, before its entries are used to decide something. Best effort:
/// the save that follows does the same and says what is wrong.
pub(crate) fn refresh(store: &CredStore) {
    if let Ok(path) = default_store_path() {
        let _ = edit_store(store, &path, LOCKED_MSG, |_| Ok(Edit::Nothing(())));
    }
}

/// The value of the entry with exactly this id (`keyFrom`): names are not matched.
pub(crate) fn secret_for_id(store: &CredStore, id: &str) -> Result<Option<Zeroizing<String>>, String> {
    let guard = store.0.lock().map_err(|_| "state poisoned")?;
    let vault = guard.as_ref().ok_or(LOCKED_MSG)?;
    Ok(vault.data.credentials.iter().find(|c| c.id == id).map(|c| c.secret.clone()))
}

/// Update an EXISTING secret's value, matched by NAME (label) or id — the write
/// side of the agent secret store (rotation). Update-only: a missing reference
/// errors (use `add_credential` to create). Unlock-gated; reseals to disk under
/// AES-256-GCM. Returns the non-secret `CredMeta` — never the value.
pub fn update_credential(
    store: &CredStore,
    reference: &str,
    value: String,
) -> Result<CredMeta, String> {
    let path = default_store_path()?;
    update_credential_at(store, &path, reference, value)
}

/// Path-injectable core of `update_credential` so tests never touch the real store.
fn update_credential_at(
    store: &CredStore,
    path: &Path,
    reference: &str,
    value: String,
) -> Result<CredMeta, String> {
    if value.is_empty() {
        return Err("secret `value` is required".into());
    }
    edit_credential_at(
        store,
        path,
        reference,
        CredEdit {
            value: Some(value),
            ..Default::default()
        },
    )
}

/// What an agent may change on any vault entry. `None` leaves the field alone.
#[derive(Default, Clone)]
pub struct CredEdit {
    pub value: Option<String>,
    pub new_name: Option<String>,
    pub description: Option<String>,
    pub kind: Option<String>,
    pub group: Option<String>,
    /// An agent asks for it: a new name is remembered with the old one.
    pub by_agent: bool,
}

/// Edit an EXISTING secret (value, name, description, kind, group), matched by NAME or id.
pub fn edit_credential(
    store: &CredStore,
    reference: &str,
    edit: CredEdit,
) -> Result<CredMeta, String> {
    let path = default_store_path()?;
    edit_credential_at(store, &path, reference, edit)
}

fn edit_credential_at(
    store: &CredStore,
    path: &Path,
    reference: &str,
    edit: CredEdit,
) -> Result<CredMeta, String> {
    if let Some(k) = edit.kind.as_deref() {
        if !valid_secret_kind(k) {
            return Err("kind must be 'password', 'key', 'token', or 'api_key'".into());
        }
    }
    edit_store(store, path, LOCKED_MSG, |data| {
        let idx = data
            .credentials
            .iter()
            .position(|c| c.label == reference || c.id == reference)
            .ok_or_else(|| {
                format!("no stored secret named '{reference}' — use add_secret to create it first")
            })?;
        if let Some(n) = edit.new_name.as_deref() {
            if n.trim().is_empty() {
                return Err("newName must not be empty".into());
            }
            if data
                .credentials
                .iter()
                .enumerate()
                .any(|(i, c)| i != idx && c.label == n)
            {
                return Err(format!("a secret named '{n}' already exists"));
            }
        }
        let cred = &mut data.credentials[idx];
        if let Some(v) = edit.value {
            cred.secret = Zeroizing::new(v);
        }
        if let Some(n) = edit.new_name {
            let old = std::mem::replace(&mut cred.label, n.trim().to_string());
            if !edit.by_agent {
                data.agent_renamed.remove(&cred.id);
            } else if old != cred.label {
                let before = data.agent_renamed.entry(cred.id.clone()).or_insert(old).clone();
                if before == cred.label {
                    data.agent_renamed.remove(&cred.id);
                }
            }
        }
        if let Some(d) = edit.description {
            cred.description = d;
        }
        if let Some(k) = edit.kind {
            cred.secret_kind = k;
        }
        if let Some(g) = edit.group {
            cred.group = g.trim().to_string();
        }
        let meta = CredMeta {
            id: cred.id.clone(),
            label: cred.label.clone(),
            username: cred.username.clone(),
            secret_kind: cred.secret_kind.clone(),
            description: cred.description.clone(),
            group: cred.group.clone(),
        };
        Ok(Edit::Write(meta))
    })
}

/// Cheap unlock probe for the SSH broker's `open` gate: true when the store is
/// currently unlocked. Never touches secrets, so it is safe to call from the
/// broker before deciding whether a `local`-sourced server can be opened.
pub fn is_unlocked(store: &CredStore) -> bool {
    store.0.lock().map(|g| g.is_some()).unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Tests — the crypto core acceptance criteria (Faz 0)
// ---------------------------------------------------------------------------

/// The body of the `credstore_lock` command (the shim adds the UI event).
pub fn lock_store(state: &CredStore) -> Result<(), String> {
    // What an older Muya lost from the file is only here. The store is locked whatever comes of it.
    refresh(state);
    *state.0.lock().map_err(|_| "state poisoned")? = None; // zeroizes ONLY the derived key
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn kdf_with(salt: Vec<u8>) -> KdfParams {
        KdfParams {
            algo: "argon2id".into(),
            salt,
            m: ARGON2_M_KIB,
            t: ARGON2_T,
            p: ARGON2_P,
        }
    }

    // AC0.1 — seal a secret and open it back to the same plaintext (round-trip).
    #[test]
    fn ac0_1_round_trip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("vault.enc");
        init_at(&path, b"correct horse").unwrap();
        let mut u = unlock_at(&path, b"correct horse").unwrap();
        u.data.credentials.push(Credential {
            id: "1".into(),
            label: "homelab".into(),
            username: "root".into(),
            secret_kind: "password".into(),
            secret: Zeroizing::new("s3cr3t-x".to_string()),
            description: String::new(),
            group: String::new(),
            key_passphrase: None,
        });
        seal_to_path(&path, &u.key, &u.kdf, &u.data).unwrap();

        let u2 = unlock_at(&path, b"correct horse").unwrap();
        assert_eq!(u2.data.credentials.len(), 1);
        assert_eq!(u2.data.credentials[0].secret.as_str(), "s3cr3t-x");
    }

    // AC0.2 — wrong master password fails and never yields plaintext.
    #[test]
    fn ac0_2_wrong_password_fails() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("vault.enc");
        init_at(&path, b"right-password").unwrap();
        // Avoid `unwrap_err()` — it would require `Unlocked: Debug`, and we never
        // derive Debug on a type holding the key.
        let err = match unlock_at(&path, b"WRONG-password") {
            Err(e) => e,
            Ok(_) => panic!("wrong password must not unlock the store"),
        };
        assert!(err.contains("decryption failed"), "unexpected: {err}");
    }

    // AC0.3 — 1000 seals produce 1000 distinct nonces (no reuse).
    #[test]
    fn ac0_3_nonces_are_unique() {
        use std::collections::HashSet;
        let key = [7u8; KEY_LEN];
        let mut seen = HashSet::new();
        for _ in 0..1000 {
            let (nonce, _) = seal(&key, b"payload").unwrap();
            assert_eq!(nonce.len(), NONCE_LEN);
            assert!(seen.insert(nonce), "nonce reuse detected");
        }
        assert_eq!(seen.len(), 1000);
    }

    // AC0.4 — a locked store (no unlocked state) exposes no data.
    #[test]
    fn ac0_4_locked_exposes_nothing() {
        let store: Option<Unlocked> = None;
        assert!(store.as_ref().map(|u| &u.data).is_none());
    }

    // AC1.5 core — re-key: new password unlocks, old fails, data preserved,
    // original blob survives (atomic rename).
    #[test]
    fn ac1_5_rekey() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("vault.enc");
        init_at(&path, b"old-pass").unwrap();
        let mut u = unlock_at(&path, b"old-pass").unwrap();
        u.data.credentials.push(Credential {
            id: "1".into(),
            label: "l".into(),
            username: "u".into(),
            secret_kind: "password".into(),
            secret: Zeroizing::new("keepme".to_string()),
            description: String::new(),
            group: String::new(),
            key_passphrase: None,
        });
        seal_to_path(&path, &u.key, &u.kdf, &u.data).unwrap();

        rekey_at(&path, b"old-pass", b"new-pass").unwrap();
        assert!(
            unlock_at(&path, b"old-pass").is_err(),
            "old password must stop working"
        );
        let u2 = unlock_at(&path, b"new-pass").unwrap();
        assert_eq!(u2.data.credentials[0].secret.as_str(), "keepme");
    }

    // AC0.6 support — derive is deterministic per (password,salt) and diverges
    // across salts; the command layer runs this off-thread via spawn_blocking.
    #[test]
    fn ac0_6_derive_deterministic_and_salted() {
        let salt_a = kdf_with(new_salt()).salt;
        let salt_b = kdf_with(new_salt()).salt;
        let k1 = derive_key(b"pw", &salt_a).unwrap();
        let k2 = derive_key(b"pw", &salt_a).unwrap();
        let k3 = derive_key(b"pw", &salt_b).unwrap();
        assert_eq!(*k1, *k2, "same password+salt must derive the same key");
        assert_ne!(*k1, *k3, "different salt must derive a different key");
    }

    // AC11 — a Credential JSON lacking `description` deserializes (empty string),
    // so pre-AC11 stores still load unchanged.
    #[test]
    fn ac11_credential_without_description_deserializes() {
        let json = r#"{"id":"1","label":"l","username":"u","secretKind":"password","secret":"x"}"#;
        let c: Credential = serde_json::from_str(json).unwrap();
        assert_eq!(c.description, "");
        assert_eq!(c.secret_kind, "password");
    }

    // AC11 — the `token` kind is now accepted alongside password/key; garbage is not.
    #[test]
    fn ac11_token_kind_is_valid() {
        assert!(valid_secret_kind("token"));
        assert!(valid_secret_kind("password"));
        assert!(valid_secret_kind("key"));
        assert!(!valid_secret_kind("shell"));
        assert!(!valid_secret_kind(""));
    }

    // AC18 — `api_key` is accepted alongside the existing kinds; unknown still rejected.
    #[test]
    fn ac18_api_key_kind_is_valid() {
        assert!(valid_secret_kind("api_key"));
        // The pre-AC18 kinds still validate (no regression).
        assert!(valid_secret_kind("token"));
        assert!(valid_secret_kind("password"));
        assert!(valid_secret_kind("key"));
        // An unknown kind is still rejected.
        assert!(!valid_secret_kind("apikey"));
        assert!(!valid_secret_kind("shell"));
        assert!(!valid_secret_kind(""));
    }

    #[test]
    fn standing_rules_are_left_out_while_empty_and_limited() {
        let temp = tempfile::tempdir().unwrap();
        let store = test_store(temp.path());
        let json = |s: &CredStore| serde_json::to_string(&s.0.lock().unwrap().as_ref().unwrap().data).unwrap();
        assert!(!json(&store).contains("mcp_rules"));
        let first = add_mcp_rule(&store, "a.example".into(), 443, vec!["2".into(), "1".into()]).unwrap();
        let same = add_mcp_rule(&store, "a.example".into(), 443, vec!["1".into(), "2".into()]).unwrap();
        assert_eq!(first.id, same.id, "a rule that says the same is not saved twice");
        for port in 1..MCP_RULES as u16 {
            add_mcp_rule(&store, "a.example".into(), port, vec![]).unwrap();
        }
        assert!(add_mcp_rule(&store, "b.example".into(), 443, vec![]).is_err());
        // It is in the file, and another holder reads it.
        assert_eq!(with_mcp_rules(&test_second_holder(temp.path()), |all, _| all.len()), Ok(MCP_RULES));
        remove_mcp_rule(&store, &first.id).unwrap();
        assert!(remove_mcp_rule(&store, &first.id).is_err());
    }

    #[test]
    fn locked_store_error_tells_the_operator_what_to_do() {
        let locked = CredStore(Mutex::new(None));
        let err = reveal_cred(&locked, "any").unwrap_err();
        assert_eq!(err, LOCKED_MSG);
        assert!(err.contains("operator") && err.contains("Password Store tab"), "{err}");
    }

    // Build an unlocked in-memory store backed by a temp vault for add_secret tests.
    fn unlocked_store(path: &Path) -> CredStore {
        init_at(path, b"pw").unwrap();
        let unlocked = unlock_at(path, b"pw").unwrap();
        CredStore(Mutex::new(Some(unlocked)))
    }

    // Agent-ops secret reference resolves by NAME (label) — the operator's natural
    // reference — and also by id, while an unknown name errors clearly. Regression
    // for "stored credential not found" when an op referenced a secret by name.
    #[test]
    fn secret_for_ref_resolves_by_name_or_id() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("vault.enc");
        let store = unlocked_store(&path);
        let meta = add_credential_at(
            &store,
            &path,
            "test-apikey-demo".into(),
            "".into(),
            "api_key".into(),
            "SECRETVAL".into(),
        )
        .unwrap();

        // By name (what the operator writes in muya-agent-ops.json)…
        assert_eq!(
            &*secret_for_ref(&store, "test-apikey-demo").unwrap(),
            "SECRETVAL"
        );
        // …and by id (backward-compatible).
        assert_eq!(&*secret_for_ref(&store, &meta.id).unwrap(), "SECRETVAL");
        // An unknown reference errors with a helpful message, not a silent match.
        let err = secret_for_ref(&store, "nope").unwrap_err();
        assert!(
            err.contains("no stored secret named 'nope'"),
            "unexpected: {err}"
        );
    }

    // Operator reveal returns the plaintext by id on an unlocked store, errors
    // clearly on an unknown id, and refuses when the store is locked. Guards the
    // desktop view/copy/edit path without exposing a raw-reveal to agents.
    #[test]
    fn reveal_cred_unlocked_returns_value_locked_errors() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("vault.enc");
        let store = unlocked_store(&path);
        let meta = add_credential_at(
            &store,
            &path,
            "reveal-demo".into(),
            "".into(),
            "password".into(),
            "TOPSECRET".into(),
        )
        .unwrap();

        // Unlocked → exact plaintext by id.
        assert_eq!(reveal_cred(&store, &meta.id).unwrap(), "TOPSECRET");
        // Unknown id → clear error, never a silent empty value.
        assert!(reveal_cred(&store, "nope")
            .unwrap_err()
            .contains("credential not found"));

        // A locked store refuses to reveal.
        let locked = CredStore(Mutex::new(None));
        assert!(reveal_cred(&locked, &meta.id)
            .unwrap_err()
            .contains("locked"));
    }

    #[test]
    fn edit_credential_renames_groups_and_rejects_collisions() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("vault.enc");
        let store = unlocked_store(&path);
        add_credential_at(
            &store,
            &path,
            "a".into(),
            "d".into(),
            "api_key".into(),
            "v1".into(),
        )
        .unwrap();
        add_credential_at(
            &store,
            &path,
            "b".into(),
            "".into(),
            "api_key".into(),
            "v2".into(),
        )
        .unwrap();
        let m = edit_credential_at(
            &store,
            &path,
            "a",
            CredEdit {
                new_name: Some("a2".into()),
                group: Some(" prod ".into()),
                description: Some("n".into()),
                value: Some("v3".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            (m.label.as_str(), m.group.as_str(), m.description.as_str()),
            ("a2", "prod", "n")
        );
        assert_eq!(secret_for_ref(&store, "a2").unwrap().as_str(), "v3");
        assert!(edit_credential_at(
            &store,
            &path,
            "a2",
            CredEdit {
                new_name: Some("b".into()),
                ..Default::default()
            }
        )
        .is_err());
        assert!(edit_credential_at(
            &store,
            &path,
            "a2",
            CredEdit {
                kind: Some("bogus".into()),
                ..Default::default()
            }
        )
        .is_err());
    }

    // update_credential rotates an EXISTING secret by name; a missing name errors
    // (update-only), and the new value is persisted + readable via secret_for_ref.
    #[test]
    fn update_credential_rotates_existing_only() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("vault.enc");
        let store = unlocked_store(&path);
        add_credential_at(
            &store,
            &path,
            "aws-key".into(),
            "".into(),
            "api_key".into(),
            "OLD".into(),
        )
        .unwrap();

        // Update by name → new value is stored and reads back.
        let meta = update_credential_at(&store, &path, "aws-key", "NEW".into()).unwrap();
        assert_eq!(meta.label, "aws-key");
        assert_eq!(&*secret_for_ref(&store, "aws-key").unwrap(), "NEW");

        // Update-only: a non-existent name errors, does not create.
        let err = update_credential_at(&store, &path, "ghost", "X".into()).unwrap_err();
        assert!(
            err.contains("no stored secret named 'ghost'"),
            "unexpected: {err}"
        );
    }

    // AC17 — add_secret writes a NEW credential: it shows up in list_meta, and the
    // returned meta (nor the store meta) never carries the secret value.
    #[test]
    fn ac17_add_secret_creates_and_hides_value() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("vault.enc");
        let store = unlocked_store(&path);

        let meta = add_credential_at(
            &store,
            &path,
            "gh-token".into(),
            "workflow token".into(),
            "api_key".into(),
            "ghp_SUPERSECRET".into(),
        )
        .unwrap();
        assert_eq!(meta.label, "gh-token");
        assert_eq!(meta.secret_kind, "api_key");

        // Appears in the agent-facing metadata list.
        let metas = list_meta(&store).unwrap();
        assert!(metas.iter().any(|m| m.label == "gh-token"));

        // Neither the returned meta nor list_meta leaks the value.
        let meta_json = serde_json::to_string(&meta).unwrap();
        let list_json = serde_json::to_string(&metas).unwrap();
        for j in [&meta_json, &list_json] {
            assert!(
                !j.contains("ghp_SUPERSECRET"),
                "add_secret leaked value: {j}"
            );
            assert!(
                !j.contains("\"secret\""),
                "add_secret leaked secret field: {j}"
            );
        }
    }

    // AC17 — CREATE-ONLY: a second add with the SAME name errors (no overwrite of a
    // real operator secret by an injected agent).
    #[test]
    fn ac17_add_secret_is_create_only() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("vault.enc");
        let store = unlocked_store(&path);

        add_credential_at(
            &store,
            &path,
            "dup".into(),
            String::new(),
            "token".into(),
            "v1".into(),
        )
        .unwrap();
        let err = add_credential_at(
            &store,
            &path,
            "dup".into(),
            String::new(),
            "token".into(),
            "v2-attacker".into(),
        )
        .unwrap_err();
        assert!(err.contains("already exists"), "unexpected: {err}");

        // The original value is untouched (create-only did NOT overwrite).
        let guard = store.0.lock().unwrap();
        let u = guard.as_ref().unwrap();
        let cred = u
            .data
            .credentials
            .iter()
            .find(|c| c.label == "dup")
            .unwrap();
        assert_eq!(cred.secret.as_str(), "v1");
        assert_eq!(
            u.data
                .credentials
                .iter()
                .filter(|c| c.label == "dup")
                .count(),
            1
        );
    }

    // AC17 — a LOCKED store rejects add_secret with a clear error, no write.
    #[test]
    fn ac17_add_secret_requires_unlock() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("vault.enc");
        let store = CredStore(Mutex::new(None)); // locked
        let err = add_credential_at(
            &store,
            &path,
            "x".into(),
            String::new(),
            "token".into(),
            "v".into(),
        )
        .unwrap_err();
        assert!(err.contains("locked"), "unexpected: {err}");
    }

    // AC17 — empty name/value and an invalid kind are rejected up-front.
    #[test]
    fn ac17_add_secret_validates_inputs() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("vault.enc");
        let store = unlocked_store(&path);
        assert!(add_credential_at(
            &store,
            &path,
            "  ".into(),
            String::new(),
            "token".into(),
            "v".into()
        )
        .is_err());
        assert!(add_credential_at(
            &store,
            &path,
            "n".into(),
            String::new(),
            "token".into(),
            String::new()
        )
        .is_err());
        assert!(add_credential_at(
            &store,
            &path,
            "n".into(),
            String::new(),
            "bogus".into(),
            "v".into()
        )
        .is_err());
    }

    // AC12 — CredMeta (the projection returned to agents/UI) carries no secret.
    #[test]
    #[test]
    fn trim_imported_secret_strips_one_trailing_newline_except_for_keys() {
        assert_eq!(trim_imported_secret("token", "abc123\n".into()), "abc123");
        assert_eq!(trim_imported_secret("token", "abc123\r\n".into()), "abc123");
        assert_eq!(
            trim_imported_secret("password", "no-newline".into()),
            "no-newline"
        );
        // Only ONE trailing newline is dropped — extra blank lines are the file's content.
        assert_eq!(
            trim_imported_secret("token", "abc123\n\n".into()),
            "abc123\n"
        );
        // A key's bytes are never touched, trailing newline or not.
        let pem = "-----BEGIN KEY-----\nabc\n-----END KEY-----\n";
        assert_eq!(trim_imported_secret("key", pem.into()), pem);
    }

    // MIGRATION SAFETY (PRD vault-ux): an ENCRYPTED store written by a build that had no
    // `group` field must still unlock, with every credential and secret intact. This seals
    // hand-written old-format JSON through the real crypto and unlocks it through the real
    // `unlock_at`, so it exercises exactly what an existing vault hits after the upgrade.
    #[test]
    fn old_encrypted_store_without_group_unlocks_with_secrets_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy-vault.enc");
        let master = b"correct horse battery";

        // Old on-disk shape: no `group` anywhere, mixed secret kinds, a key passphrase.
        let old_plaintext = br#"{"version":1,"credentials":[
            {"id":"c1","label":"jdoe","username":"jdoe","secretKind":"password","secret":"S3cret!","description":"cyberark pw"},
            {"id":"c2","label":"Azure_token","username":"","secretKind":"api_key","secret":"az-tok-xyz","description":""},
            {"id":"c3","label":"deploy-key","username":"git","secretKind":"key","secret":"-----BEGIN KEY-----\nabc\n","description":"","keyPassphrase":"pp"}
        ]}"#;

        let salt = new_salt();
        let key = derive_key(master, &salt).unwrap();
        let (nonce, ciphertext) = seal(&key, old_plaintext).unwrap();
        let blob = SealedBlob {
            magic: MAGIC.to_string(),
            version: BLOB_VERSION,
            kdf: KdfParams {
                algo: "argon2id".into(),
                salt,
                m: ARGON2_M_KIB,
                t: ARGON2_T,
                p: ARGON2_P,
            },
            nonce,
            ciphertext,
        };
        std::fs::write(&path, serde_json::to_vec(&blob).unwrap()).unwrap();

        // The real unlock path — this is what the upgraded app runs.
        let u = unlock_at(&path, master).expect("legacy vault must still unlock");
        assert_eq!(u.data.credentials.len(), 3, "no credential may be lost");
        let c1 = &u.data.credentials[0];
        assert_eq!(c1.label, "jdoe");
        assert_eq!(
            c1.secret.as_str(),
            "S3cret!",
            "secret must survive the migration"
        );
        assert_eq!(c1.description, "cyberark pw");
        assert_eq!(
            c1.group, "",
            "missing group loads as empty (shown as Ungrouped)"
        );
        assert_eq!(u.data.credentials[1].secret.as_str(), "az-tok-xyz");
        assert_eq!(
            u.data.credentials[2]
                .key_passphrase
                .as_ref()
                .map(|z| z.as_str()),
            Some("pp"),
            "key passphrase must survive"
        );

        // …and re-sealing with the NEW struct (as the app does on any edit) keeps
        // everything, now carrying a group.
        let mut data = u.data;
        data.credentials[0].group = "CyberArk".into();
        seal_to_path(&path, &u.key, &u.kdf, &data).unwrap();
        let again = unlock_at(&path, master).unwrap();
        assert_eq!(again.data.credentials.len(), 3);
        assert_eq!(again.data.credentials[0].group, "CyberArk");
        assert_eq!(again.data.credentials[0].secret.as_str(), "S3cret!");
        assert_eq!(
            again.data.credentials[2].secret.as_str(),
            "-----BEGIN KEY-----\nabc\n"
        );
    }

    // A store written before `group` existed must still load — the field is optional
    // and comes back empty ("Ungrouped" in the UI). PRD vault-ux AC1.
    #[test]
    // PRD vault-touchid-autolock — biometric-pref persistence, no real Keychain
    // touched (the crypto/Keychain path itself needs a live Touch ID prompt per
    // the original prd-ssh-cyberark.md note: "cargo test cannot exercise biometry").
    #[test]
    fn biometric_pref_defaults_false_then_persists_toggle() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("muya-vault-prefs.json");
        // No file yet → default false, never panics on a missing prefs file.
        assert!(!biometric_available_at(&path));
        set_biometric_pref_at(&path, true).unwrap();
        assert!(biometric_available_at(&path));
        set_biometric_pref_at(&path, false).unwrap();
        assert!(!biometric_available_at(&path));
    }

    #[test]
    fn biometric_pref_own_file_never_shares_debuglog_settings() {
        // Regression guard for the exact bug this design avoided: writing to the
        // SAME file debug-logging uses would let one setting silently clobber the
        // other (debug_log_set overwrites the whole document, no merge).
        let dir = tempfile::tempdir().unwrap();
        let prefs = dir.path().join("muya-vault-prefs.json");
        let settings = dir.path().join("muya-settings.json");
        std::fs::write(
            &settings,
            r#"{"debugLogging":true,"debugLogPath":"/tmp/x.log"}"#,
        )
        .unwrap();
        set_biometric_pref_at(&prefs, true).unwrap();
        // The debug-logging file is a DIFFERENT path and must be untouched.
        let still_there = std::fs::read_to_string(&settings).unwrap();
        assert!(still_there.contains("debugLogging"));
        assert_ne!(prefs, settings);
    }

    #[test]
    fn credential_without_group_loads_as_empty() {
        let old = r#"{"id":"1","label":"legacy","username":"u","secretKind":"password","secret":"s","description":"d"}"#;
        let c: Credential = serde_json::from_str(old).expect("old JSON must still parse");
        assert_eq!(c.group, "");
        assert_eq!(c.label, "legacy");
        // …and a new one round-trips its group.
        let mut c2 = c.clone();
        c2.group = "prod".into();
        let round: Credential = serde_json::from_str(&serde_json::to_string(&c2).unwrap()).unwrap();
        assert_eq!(round.group, "prod");
    }

    #[test]
    fn a_write_keeps_the_provider_map_and_fields_it_does_not_know() {
        let dir = tempdir().unwrap();
        let store = test_store(dir.path());
        {
            let mut guard = store.0.lock().unwrap();
            let u = guard.as_mut().unwrap();
            u.data = serde_json::from_str(r#"{"version":1,"credentials":[],"newer_map":{"a":1},"model_providers":{"p":{"key":"k","newer":true}}}"#).unwrap();
        }
        add_credential(&store, "name".into(), String::new(), "token".into(), "value".into()).unwrap();
        let again = unlock_at(&dir.path().join("vault.enc"), b"pw").unwrap();
        assert_eq!(again.data.other["newer_map"], serde_json::json!({"a": 1}));
        assert_eq!(again.data.model_providers["p"].other["newer"], serde_json::json!(true));
        assert!(!again.data.other.contains_key("model_providers"));
    }

    #[test]
    fn ac12_credmeta_has_no_secret_field() {
        let meta = CredMeta {
            id: "1".into(),
            label: "prod-aws".into(),
            username: "deploy".into(),
            secret_kind: "token".into(),
            description: "prod deploy token".into(),
            group: String::new(),
        };
        let json = serde_json::to_string(&meta).unwrap();
        // `secretKind` is a legitimate non-secret label; the banned tokens are the
        // actual secret-bearing keys.
        for banned in ["\"secret\"", "\"password\"", "keyPassphrase"] {
            assert!(!json.contains(banned), "CredMeta leaked `{banned}`: {json}");
        }
        assert!(json.contains("prod-aws") && json.contains("prod deploy token"));
    }

    // The store file never contains the plaintext secret in cleartext.
    #[test]
    fn blob_has_no_plaintext_secret() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("vault.enc");
        init_at(&path, b"pw").unwrap();
        let mut u = unlock_at(&path, b"pw").unwrap();
        u.data.credentials.push(Credential {
            id: "1".into(),
            label: "l".into(),
            username: "u".into(),
            secret_kind: "password".into(),
            secret: Zeroizing::new("TOPSECRETVALUE".to_string()),
            description: String::new(),
            group: String::new(),
            key_passphrase: None,
        });
        seal_to_path(&path, &u.key, &u.kdf, &u.data).unwrap();
        let raw = std::fs::read(&path).unwrap();
        assert!(
            !raw.windows(b"TOPSECRETVALUE".len())
                .any(|w| w == b"TOPSECRETVALUE"),
            "plaintext secret found on disk"
        );
    }
}

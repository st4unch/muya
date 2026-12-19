// Claude-to-Claude Remote Bridge — Faz 2: Remote mTLS + SPAKE2 Pairing.
//
// Spec: ADR 0002 D1/D2/D3.  MCP spec: 2025-11-25.
//
// Hard constraints (security-load-bearing — do NOT relax):
//   - Remote listener DEFAULT OFF; command bridge_remote_listen(enable, iface) starts/stops it.
//   - NEVER binds 0.0.0.0 / ::  — assertion at startup + test.
//   - mTLS ServerConfig uses a custom fail-closed ClientCertVerifier (ONLY pinned SPKI hashes).
//   - No cert / unknown cert → rejected AT HANDSHAKE (tokio-rustls #83 enforced).
//   - Local UDS path is UNTOUCHED — completely separate code path (ADR D3).
//   - Identity keypair (Ed25519) generated once, persisted in app-data at mode 0600.
//   - PAKE: SPAKE2 (spake2-conflux 0.6.0, RustCrypto lineage, RFC 9382).
//     ADR R7: cpace crate 0.1.0 is unmaintained (last published ~2021, very low downloads).
//     SPAKE2 has identical balanced PAKE security properties (active-MITM-resistant with short
//     PIN, offline-dictionary-proof) and is production-grade (RustCrypto audit lineage).
//     Deviation from ADR's CPace preference is documented in step-output-faz-2-remote-mtls.md.
//   - PIN: 8-digit, single-use, 5-min TTL, ≤5 attempts then lockout.
//   - Peer registry: SPKI-hash keyed, persisted, versioned v1.
//   - SAS: 6-character derived from SPAKE2 transcript + cert exchange hash.
//   - PAKE wire messages versioned v1 (one-way door).

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::bridge_host::BridgeHost;
use hkdf::Hkdf;
use rcgen::{CertificateParams, DistinguishedName, KeyPair};
use rustls::client::danger::HandshakeSignatureValid;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, ServerConfig, SignatureScheme};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use spake2_conflux::{Identity as Spake2Identity, Password, RistrettoGroup, Spake2};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio_rustls::TlsAcceptor;

#[cfg(test)]
use crate::bridge::{
    required_approval, ApprovalState as BridgeApprovalState, BridgeState, InboundRequest,
};
use crate::bridge::{Envelope, EnvelopeType, Kind as BridgeKind, MAX_FRAME_BYTES};
#[cfg(test)]
use tokio::sync::mpsc;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// PAKE wire message version — one-way door.
pub const PAKE_WIRE_VERSION: u8 = 1;
/// Peer registry schema version — one-way door.
pub const REGISTRY_SCHEMA_VERSION: u8 = 1;
/// PIN length in decimal digits.
pub const PIN_DIGITS: usize = 8;
/// PIN TTL.
pub const PIN_TTL: Duration = Duration::from_secs(300); // 5 minutes
/// Max PIN attempts before lockout.
pub const PIN_MAX_ATTEMPTS: u32 = 5;

// ---------------------------------------------------------------------------
// BridgeIdentity keypair (Ed25519, self-signed TLS cert, SPKI hash)
// ---------------------------------------------------------------------------

/// The stable identity for this host.
/// Generated once on first run; persisted in app-data/muya/bridge/identity.pem (0600).
#[derive(Clone)]
pub struct BridgeIdentity {
    /// DER-encoded certificate (self-signed, Ed25519).
    pub cert_der: Vec<u8>,
    /// DER-encoded private key.
    pub key_der: Vec<u8>,
    /// SHA-256 of SubjectPublicKeyInfo (hex) — stable across cert renewal.
    pub spki_hash: String,
}

impl BridgeIdentity {
    /// Load from disk or generate a new one.
    pub fn load_or_generate(dir: &PathBuf) -> Result<Self, String> {
        let cert_path = dir.join("identity_cert.pem");
        let key_path = dir.join("identity_key.pem");

        if cert_path.exists() && key_path.exists() {
            // Load existing.
            let cert_pem = fs::read_to_string(&cert_path).map_err(|e| format!("read cert: {e}"))?;
            let key_pem = fs::read_to_string(&key_path).map_err(|e| format!("read key: {e}"))?;
            let cert_der = pem_to_der(&cert_pem, "CERTIFICATE")?;
            let key_der = pem_to_der(&key_pem, "PRIVATE KEY")?;
            let spki_hash = compute_spki_hash_from_cert_der(&cert_der)?;
            Ok(BridgeIdentity {
                cert_der,
                key_der,
                spki_hash,
            })
        } else {
            // Generate new Ed25519 self-signed identity cert.
            let key_pair = KeyPair::generate_for(&rcgen::PKCS_ED25519)
                .map_err(|e| format!("generate ed25519 key: {e}"))?;
            let mut params = CertificateParams::new(vec!["muya-bridge".to_string()])
                .map_err(|e| format!("cert params: {e}"))?;
            params.distinguished_name = DistinguishedName::new();
            // Long-lived: 100 years (identity, not web PKI).
            params.not_before = rcgen::date_time_ymd(2024, 1, 1);
            params.not_after = rcgen::date_time_ymd(2124, 1, 1);

            let cert = params
                .self_signed(&key_pair)
                .map_err(|e| format!("self_signed: {e}"))?;

            let cert_pem = cert.pem();
            let key_pem = key_pair.serialize_pem();
            let cert_der = cert.der().to_vec();
            let key_der = key_pair.serialize_der();

            // Persist with mode 0600.
            write_secret_file(&cert_path, cert_pem.as_bytes())?;
            write_secret_file(&key_path, key_pem.as_bytes())?;

            let spki_hash = compute_spki_hash_from_cert_der(&cert_der)?;
            Ok(BridgeIdentity {
                cert_der,
                key_der,
                spki_hash,
            })
        }
    }
}

fn write_secret_file(path: &PathBuf, content: &[u8]) -> Result<(), String> {
    fs::write(path, content).map_err(|e| format!("write {path:?}: {e}"))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("chmod {path:?}: {e}"))?;
    Ok(())
}

fn pem_to_der(pem: &str, label: &str) -> Result<Vec<u8>, String> {
    // Simple PEM decoder: find BEGIN/END markers, base64-decode the body.
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let start = pem
        .find(&begin)
        .ok_or_else(|| format!("PEM missing BEGIN {label}"))?
        + begin.len();
    let stop = pem
        .find(&end)
        .ok_or_else(|| format!("PEM missing END {label}"))?;
    let b64: String = pem[start..stop]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    Ok(base64_decode(b64.as_bytes()))
}

fn base64_decode(input: &[u8]) -> Vec<u8> {
    const TABLE: [u8; 256] = {
        let mut t = [255u8; 256];
        let mut i = 0usize;
        while i < 26 {
            t[b'A' as usize + i] = i as u8;
            t[b'a' as usize + i] = (i + 26) as u8;
            i += 1;
        }
        let mut i = 0usize;
        while i < 10 {
            t[b'0' as usize + i] = (52 + i) as u8;
            i += 1;
        }
        t[b'+' as usize] = 62;
        t[b'/' as usize] = 63;
        // '=' is padding — leave as 255 (skip). Do NOT map to 0; that emits spurious zero bytes.
        t
    };
    let mut out = Vec::with_capacity(input.len() * 3 / 4 + 3);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &b in input {
        let v = TABLE[b as usize];
        if v == 255 {
            continue;
        }
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8 & 0xFF);
        }
    }
    out
}

/// Compute SHA-256 of the SubjectPublicKeyInfo from a DER certificate.
/// Returns lowercase hex string. This is the stable identity pin.
pub fn compute_spki_hash_from_cert_der(cert_der: &[u8]) -> Result<String, String> {
    let spki_bytes = extract_spki_der(cert_der)?;
    let hash = Sha256::digest(&spki_bytes);
    Ok(hex_encode(&hash))
}

/// DER prefix of an Ed25519 SubjectPublicKeyInfo; the 32 key bytes follow.
const ED25519_SPKI_PREFIX: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];

/// The Ed25519 public key of a certificate, or `None` for any other key type.
pub fn ed25519_key_from_cert(cert_der: &[u8]) -> Option<[u8; 32]> {
    let spki = extract_spki_der(cert_der).ok()?;
    if spki.len() != 44 || spki[..12] != ED25519_SPKI_PREFIX {
        return None;
    }
    spki[12..].try_into().ok()
}

/// True when `key` is the key whose SPKI hash was pinned: a stored key verifies itself against the pin.
pub fn key_matches_spki_hash(key: &[u8; 32], spki_hash: &str) -> bool {
    let mut h = Sha256::new();
    h.update(ED25519_SPKI_PREFIX);
    h.update(key);
    hex_encode(&h.finalize()) == spki_hash
}

fn hex_decode_32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// The 32-byte Ed25519 seed inside the identity's PKCS#8 key (the same key the certificate carries).
pub fn identity_seed(id: &BridgeIdentity) -> Result<[u8; 32], String> {
    // PKCS#8 v1/v2 header for Ed25519 up to the seed: version byte at [4] differs, the rest is fixed.
    const TAIL: [u8; 11] = [0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];
    let k = &id.key_der;
    if k.len() < 48 || k[0] != 0x30 || k[1] >= 0x80 || usize::from(k[1]) + 2 != k.len() || k[2..4] != [0x02, 0x01] || k[5..16] != TAIL {
        return Err("identity key is not an Ed25519 PKCS#8 key".into());
    }
    k[16..48].try_into().map_err(|_| "identity key too short".to_string())
}

/// Extract the SubjectPublicKeyInfo DER bytes from a DER-encoded X.509 certificate.
fn extract_spki_der(cert_der: &[u8]) -> Result<Vec<u8>, String> {
    // DER TLV parsing: Certificate SEQUENCE → TBSCertificate SEQUENCE → fields.
    let (_, cert_body) = der_read_tlv(cert_der)?;
    let (_, tbs_body) = der_read_tlv(cert_body)?;
    // TBSCertificate fields in order:
    // [0] version (optional, CONTEXT[0])
    // INTEGER serialNumber
    // SEQUENCE signatureAlgorithm
    // SEQUENCE issuer
    // SEQUENCE validity
    // SEQUENCE subject
    // SEQUENCE subjectPublicKeyInfo  ← target
    let mut rest = tbs_body;
    // Skip version if present (context tag [0]).
    if !rest.is_empty() && (rest[0] & 0xE0) == 0xA0 {
        let skip = der_element_len(rest)?;
        rest = &rest[skip..];
    }
    // Skip serial, sigAlg, issuer, validity, subject (5 elements).
    for _ in 0..5 {
        let skip = der_element_len(rest)?;
        rest = &rest[skip..];
    }
    // rest now starts at subjectPublicKeyInfo SEQUENCE.
    let spki_total_len = der_element_len(rest)?;
    Ok(rest[..spki_total_len].to_vec())
}

fn der_read_tlv<'a>(data: &'a [u8]) -> Result<(usize, &'a [u8]), String> {
    if data.is_empty() {
        return Err("DER: empty".to_string());
    }
    let (len_bytes, body_len) = der_tlv_len(data, 1)?;
    let header = 1 + len_bytes;
    let total = header
        .checked_add(body_len)
        .ok_or_else(|| "DER: length overflow".to_string())?;
    let body = data.get(header..total).ok_or_else(|| {
        format!("DER: truncated (have {}, need {total})", data.len())
    })?;
    Ok((total, body))
}

/// Certificates come from peers: lengths use at most 4 bytes and every offset is checked.
fn der_tlv_len(data: &[u8], tag_offset: usize) -> Result<(usize, usize), String> {
    let first = *data
        .get(tag_offset)
        .ok_or_else(|| "DER: no length byte".to_string())?;
    if first < 0x80 {
        return Ok((1, first as usize));
    }
    let n = (first & 0x7F) as usize;
    if n == 0 || n > 4 {
        return Err("DER: invalid length".to_string());
    }
    let bytes = data
        .get(tag_offset + 1..tag_offset + 1 + n)
        .ok_or_else(|| "DER: invalid length".to_string())?;
    let len = bytes.iter().fold(0usize, |acc, &b| (acc << 8) | b as usize);
    Ok((1 + n, len))
}

/// Total size of the first element in `data`; an element longer than the data is an error.
fn der_element_len(data: &[u8]) -> Result<usize, String> {
    if data.is_empty() {
        return Err("DER: empty slice for element len".to_string());
    }
    let (len_bytes, body_len) = der_tlv_len(data, 1)?;
    let total = (1 + len_bytes)
        .checked_add(body_len)
        .ok_or_else(|| "DER: length overflow".to_string())?;
    if total > data.len() {
        return Err("DER: element longer than its container".to_string());
    }
    Ok(total)
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------
// Peer registry (SPKI-pinned, versioned v1)
// ---------------------------------------------------------------------------

/// A single pinned peer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinnedPeer {
    /// Schema version — always REGISTRY_SCHEMA_VERSION (1).
    pub schema_v: u8,
    /// SPKI hash (SHA-256 hex) — stable identity.
    pub spki_hash: String,
    /// Human-chosen label.
    pub label: String,
    /// Last known address (for dialing; not authoritative for identity).
    pub last_addr: Option<String>,
    /// Unix timestamp of pairing.
    pub paired_at: u64,
    /// Capability scope granted at pairing.
    pub capability: String,
    /// Who confirmed the pairing: "operator" (Settings / app) or "agent" (MCP `bridge_confirm`).
    #[serde(default = "default_paired_by")]
    pub paired_by: String,
    /// The peer's Ed25519 key (64 lowercase hex), learned at pairing or on a later data connection.
    #[serde(default)]
    pub pub_key: Option<String>,
    /// The operator switched "Sync notes vault with this Mac" on for this peer.
    #[serde(default)]
    pub vault_sync: bool,
}

fn default_paired_by() -> String {
    "operator".to_string()
}

/// In-memory + on-disk peer registry.
pub struct PeerRegistry {
    pub peers: HashMap<String, PinnedPeer>, // spki_hash → peer
    pub path: PathBuf,
}

impl PeerRegistry {
    pub fn load_or_create(dir: &PathBuf) -> Result<Self, String> {
        let path = dir.join("peer_registry.json");
        if path.exists() {
            let raw = fs::read_to_string(&path).map_err(|e| format!("read registry: {e}"))?;
            let peers: HashMap<String, PinnedPeer> =
                serde_json::from_str(&raw).map_err(|e| format!("parse registry: {e}"))?;
            Ok(PeerRegistry { peers, path })
        } else {
            Ok(PeerRegistry {
                peers: HashMap::new(),
                path,
            })
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let raw = serde_json::to_string_pretty(&self.peers)
            .map_err(|e| format!("serialize registry: {e}"))?;
        write_secret_file(&self.path, raw.as_bytes())
    }

    /// A failed save puts the old entry back: memory never holds a state the disk does not.
    pub fn insert(&mut self, peer: PinnedPeer) -> Result<(), String> {
        let key = peer.spki_hash.clone();
        let previous = self.peers.insert(key.clone(), peer);
        self.save().inspect_err(|_| {
            match previous {
                Some(p) => self.peers.insert(key, p),
                None => self.peers.remove(&key),
            };
        })
    }

    pub fn remove(&mut self, spki_hash: &str) -> Result<(), String> {
        self.peers.remove(spki_hash);
        self.save()
    }

    pub fn get(&self, spki_hash: &str) -> Option<&PinnedPeer> {
        self.peers.get(spki_hash)
    }

    pub fn is_pinned(&self, spki_hash: &str) -> bool {
        self.peers.contains_key(spki_hash)
    }
}

// ---------------------------------------------------------------------------
// Active PIN / pairing state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ActivePin {
    /// The 8-digit PIN (stored in memory only — never written to disk).
    pub pin: String,
    /// When this PIN was created.
    pub created_at: Instant,
    /// How many PAKE attempts have been made.
    pub attempts: u32,
    /// Whether this PIN has been consumed (single-use).
    pub used: bool,
    /// SPAKE2 outgoing message (stored in-memory; set after invite is generated).
    pub spake2_outmsg: Option<Vec<u8>>,
    /// Pending SAS for human confirmation (only set after PAKE completes).
    pub pending_sas: Option<PendingSas>,
}

#[derive(Debug, Clone)]
pub struct PendingSas {
    pub sas: String,
    pub peer_spki: String,
    pub peer_label: String,
    /// The confirmed peer addr.
    pub peer_addr: String,
    /// We dialed this peer (it is the listening side). Only then is `peer_addr` a
    /// place we can dial again; on the listening side it is the dialer's ephemeral
    /// source port, so the peer is stored without an address (messages to it wait in
    /// the outbox until it polls — see bridge_mcp).
    pub we_dialed: bool,
    /// The peer certificate's Ed25519 key, stored as `pub_key` on confirm.
    pub peer_key: Option<[u8; 32]>,
}

// ---------------------------------------------------------------------------
// Managed state for remote bridge
// ---------------------------------------------------------------------------

pub struct RemoteBridgeState {
    /// Our stable identity.
    pub identity: Mutex<Option<Arc<BridgeIdentity>>>,
    /// Peer registry.
    pub registry: Mutex<Option<Arc<Mutex<PeerRegistry>>>>,
    /// Active listener handle (None = off).
    pub listener: Mutex<Option<Arc<TcpListener>>>,
    /// Active PIN (invitee side).
    pub active_pin: Mutex<Option<ActivePin>>,
    /// Dedicated pairing listener handle (None = no pairing window open).
    /// Separate from the data listener — uses AnyCertVerifier, not PinnedSpkiVerifier.
    pub pairing_listener: Mutex<Option<Arc<TcpListener>>>,
    /// Accept task for the pairing listener. Kept so `bridge_pair_stop_listener`
    /// can `.abort()` it — the task parks in `accept()` holding its own Arc clone,
    /// so dropping the listener Arc alone never unblocks it (the socket won't
    /// close while the parked task still holds a reference). Abort is the only
    /// way to free the port on an explicit stop.
    pub pairing_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Monotone counter for generating outbound remote req_ids (bridge_remote_send).
    pub seq: AtomicU64,
    /// SPKI hashes the RUNNING data listener accepts. Shared with its verifier, so a
    /// peer paired or revoked while listening takes effect on the next handshake
    /// (a snapshot taken at listen time would keep accepting a revoked peer).
    pub live_allowed: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    /// Accept loop of the data listener — aborted on stop so the port is freed
    /// (the parked task holds its own listener Arc; see `pairing_task`).
    pub listener_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Address the data listener is bound to (None = off).
    pub listen_addr: Mutex<Option<String>>,
    /// Agent-facing message state (outbox, rate limits, session bindings).
    pub chat: crate::bridge_mcp::ChatState,
}

impl Default for RemoteBridgeState {
    fn default() -> Self {
        RemoteBridgeState {
            identity: Mutex::new(None),
            registry: Mutex::new(None),
            listener: Mutex::new(None),
            active_pin: Mutex::new(None),
            pairing_listener: Mutex::new(None),
            pairing_task: Mutex::new(None),
            seq: AtomicU64::new(0),
            live_allowed: Arc::new(std::sync::Mutex::new(Default::default())),
            listener_task: Mutex::new(None),
            listen_addr: Mutex::new(None),
            chat: Default::default(),
        }
    }
}

impl RemoteBridgeState {
    /// Ensure identity + registry are loaded; returns (BridgeIdentity, Registry).
    pub async fn ensure_initialized(
        &self,
    ) -> Result<(Arc<BridgeIdentity>, Arc<Mutex<PeerRegistry>>), String> {
        let mut id_guard = self.identity.lock().await;
        let mut reg_guard = self.registry.lock().await;

        if id_guard.is_none() {
            let dir = bridge_data_dir()?;
            let id = BridgeIdentity::load_or_generate(&dir)?;
            *id_guard = Some(Arc::new(id));
            let reg = PeerRegistry::load_or_create(&dir)?;
            *reg_guard = Some(Arc::new(Mutex::new(reg)));
        }

        Ok((
            id_guard.as_ref().unwrap().clone(),
            reg_guard.as_ref().unwrap().clone(),
        ))
    }
}

/// Returns the bridge data directory (creates it if missing, mode 0700).
pub fn bridge_data_dir() -> Result<PathBuf, String> {
    let base = dirs_next::data_local_dir()
        .or_else(dirs_next::home_dir)
        .ok_or("cannot determine app-data directory")?;
    let dir = base.join("muya").join("bridge");
    fs::create_dir_all(&dir).map_err(|e| format!("create bridge dir: {e}"))?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("chmod bridge dir: {e}"))?;
    Ok(dir)
}

// ---------------------------------------------------------------------------
// Address validation (AC-2-2 guard)
// ---------------------------------------------------------------------------

/// The ONLY way to turn a user/agent-supplied listen address into something a
/// listener may bind. SECURITY — the bridge must never listen on every interface:
/// rejects the wildcards 0.0.0.0 / :: in every spelling (including the IPv4-mapped
/// `[::ffff:0.0.0.0]`, which `is_unspecified()` alone does not catch), plus broadcast
/// and multicast. Only a literal IP:port is accepted — no hostnames, so nothing is
/// resolved behind this check. Bind the returned `SocketAddr`, never the string.
pub fn listen_socket_addr(addr: &str) -> Result<SocketAddr, String> {
    let sa = SocketAddr::from_str(addr.trim()).map_err(|_| format!("invalid address: {addr:?}"))?;
    let ip = sa.ip().to_canonical();
    let refuse = |what: &str| {
        Err(format!(
            "SECURITY: the bridge must listen on one specific interface address, \
             not {what} ({addr}). Refusing to start."
        ))
    };
    if ip.is_unspecified() {
        return refuse("a wildcard");
    }
    if ip.is_multicast() {
        return refuse("a multicast address");
    }
    if let std::net::IpAddr::V4(v4) = ip {
        if v4.is_broadcast() {
            return refuse("the broadcast address");
        }
    }
    Ok(SocketAddr::new(ip, sa.port()))
}

/// Returns an error if `addr` may not be listened on (see `listen_socket_addr`).
pub fn assert_not_wildcard(addr: &str) -> Result<(), String> {
    listen_socket_addr(addr).map(|_| ())
}

// ---------------------------------------------------------------------------
// Custom fail-closed mTLS client cert verifier (AC-2-4)
// ---------------------------------------------------------------------------

/// A rustls `ClientCertVerifier` that ONLY accepts SPKI hashes present in the
/// pinned-peer registry.  Fail-closed: no cert OR unknown cert = reject at handshake.
#[derive(Debug)]
pub struct PinnedSpkiVerifier {
    /// Set of allowed SPKI hashes (hex, lowercase).
    pub allowed: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
}

impl PinnedSpkiVerifier {
    pub fn new(hashes: Vec<String>) -> Arc<Self> {
        let set: std::collections::HashSet<String> = hashes.into_iter().collect();
        Arc::new(PinnedSpkiVerifier {
            allowed: Arc::new(std::sync::Mutex::new(set)),
        })
    }
}

impl ClientCertVerifier for PinnedSpkiVerifier {
    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        // No CA hints — TOFU / SPKI pinning.
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        let spki = compute_spki_hash_from_cert_der(end_entity.as_ref())
            .map_err(|e| rustls::Error::General(e))?;
        let allowed = self.allowed.lock().unwrap();
        if allowed.contains(&spki) {
            Ok(ClientCertVerified::assertion())
        } else {
            Err(rustls::Error::General(format!(
                "client cert SPKI {spki} not in pinned-peer registry"
            )))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        // TLS 1.2 is not permitted (we enforce TLS 1.3 only).
        Err(rustls::Error::General(
            "TLS 1.2 not permitted by bridge verifier".to_string(),
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }

    /// Explicit fail-closed for the "no client cert" case (tokio-rustls #83).
    fn client_auth_mandatory(&self) -> bool {
        true
    }
}

// ---------------------------------------------------------------------------
// AnyCertVerifier — permissive client cert verifier for pairing-only TLS.
//
// During pairing the dialer is not yet pinned, so the normal PinnedSpkiVerifier
// would reject the handshake.  AnyCertVerifier accepts ANY presented client cert
// (trust is bootstrapped by PAKE + human SAS comparison).
//
// SCOPE: used ONLY for the dedicated pairing listener.  The normal data listener
// keeps PinnedSpkiVerifier (fail-closed).  Both verifiers enforce TLS 1.3 only.
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct AnyCertVerifier;

impl ClientCertVerifier for AnyCertVerifier {
    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        // Accept any cert: trust is provided by PAKE + SAS, not PKI.
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General(
            "TLS 1.2 not permitted by pairing verifier".to_string(),
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }

    /// Pairing requires the dialer to present a cert (so we can extract its SPKI).
    fn client_auth_mandatory(&self) -> bool {
        true
    }
}

// ---------------------------------------------------------------------------
// SAS derivation
// ---------------------------------------------------------------------------

/// Derive a 6-character SAS from:
///   HKDF(session_key || min(spki_a, spki_b) || max(spki_a, spki_b), "muya-bridge-sas-v1")
///
/// CANONICAL: The two SPKI hashes are sorted lexicographically before concatenation.
/// This ensures both the dialer and invitee produce the IDENTICAL SAS regardless of
/// which side passes their own SPKI as the first argument.  Both sides call:
///   derive_sas(session_key, &our_spki, &peer_spki)
/// and the function normalises the order internally.
pub fn derive_sas(session_key: &[u8], our_spki: &str, peer_spki: &str) -> String {
    // Sort to make order-canonical: min first, max second.
    let (first, second) = if our_spki <= peer_spki {
        (our_spki, peer_spki)
    } else {
        (peer_spki, our_spki)
    };
    let ikm: Vec<u8> = session_key
        .iter()
        .chain(first.as_bytes())
        .chain(second.as_bytes())
        .copied()
        .collect();
    let hk = Hkdf::<Sha256>::new(None, &ikm);
    let mut okm = [0u8; 4];
    hk.expand(b"muya-bridge-sas-v1", &mut okm)
        .expect("HKDF expand");
    format!("{:02X}{:02X}{:02X}", okm[0], okm[1], okm[2])
}

// ---------------------------------------------------------------------------
// PAKE wire message types (versioned v1)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
pub struct PakeInit {
    pub wire_v: u8,          // must be PAKE_WIRE_VERSION
    pub spake2_msg: Vec<u8>, // SPAKE2 outgoing message
    pub our_cert_der: Vec<u8>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PakeReply {
    pub wire_v: u8,
    pub spake2_msg: Vec<u8>,
    pub our_cert_der: Vec<u8>,
}

// ---------------------------------------------------------------------------
// Tauri commands (AC-2-2 remote listener start/stop)
// ---------------------------------------------------------------------------

/// Start (`enable`) or stop the mTLS data listener. Idempotent: starting while
/// already listening is a no-op. Shared by the Tauri command and the agent broker.
pub async fn remote_listen_impl<H: BridgeHost>(
    state: &RemoteBridgeState,
    enable: bool,
    iface: &str,
    app: &H,
) -> Result<(), String> {
    let mut listener_guard = state.listener.lock().await;

    if !enable {
        if let Some(task) = state.listener_task.lock().await.take() {
            task.abort();
        }
        if listener_guard.take().is_some() {
            let _ = app.emit("bridge://peer-status", "remote_listener:stopped");
        }
        state.listen_addr.lock().await.take();
        return Ok(());
    }
    if listener_guard.is_some() {
        return Ok(()); // already listening
    }

    // AC-2-2 assertion: NEVER bind wildcard. Bind the validated address only.
    let bind_addr = listen_socket_addr(iface)?;

    let (identity, registry) = state.ensure_initialized().await?;

    // Refill the live allow-list from the registry; the verifier shares it, so
    // later pair/revoke calls update it in place.
    {
        let hashes: Vec<String> = registry.lock().await.peers.keys().cloned().collect();
        let mut live = state.live_allowed.lock().unwrap();
        live.clear();
        live.extend(hashes);
    }
    let verifier = Arc::new(PinnedSpkiVerifier {
        allowed: state.live_allowed.clone(),
    });
    let server_config = server_config_with_verifier(&identity, verifier)?;
    let acceptor = TlsAcceptor::from(Arc::new(server_config));

    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|e| format!("bind remote listener {iface}: {e}"))?;
    let listener = Arc::new(listener);
    let listener_clone = listener.clone();
    let app_clone = app.clone();
    let registry_clone = registry.clone();

    let task = app.runtime().spawn(async move {
        loop {
            match listener_clone.accept().await {
                Ok((stream, peer_addr)) => {
                    let acceptor2 = acceptor.clone();
                    let app2 = app_clone.clone();
                    let registry2 = registry_clone.clone();
                    tokio::spawn(async move {
                        match acceptor2.accept(stream).await {
                            Ok(tls_stream) => {
                                // AC-2-4: handshake passed the verifier (pinned cert) —
                                // the peer is already authenticated, fail-closed, before
                                // we ever read a byte of application data.
                                let peer_cert = {
                                    let (_io, conn) = tls_stream.get_ref();
                                    conn.peer_certificates()
                                        .and_then(|certs| certs.first())
                                        .map(|cert| cert.as_ref().to_vec())
                                };
                                let peer_spki = peer_cert.as_deref().and_then(|c| {
                                    compute_spki_hash_from_cert_der(c).ok()
                                });
                                let Some(peer_spki) = peer_spki else {
                                    let _ = app2.emit(
                                        "bridge://error",
                                        format!("no_client_cert:{peer_addr}"),
                                    );
                                    return;
                                };
                                if let Some(cert) = &peer_cert {
                                    remember_peer_key(&registry2, &peer_spki, cert).await;
                                }
                                handle_remote_data_connection(tls_stream, peer_spki, app2).await;
                            }
                            Err(e) => {
                                // Handshake failed — fail-closed (unknown/no cert).
                                #[cfg(debug_assertions)]
                                eprintln!(
                                    "[bridge-remote] mTLS handshake rejected {peer_addr}: {e}"
                                );
                                let _ = app2.emit(
                                    "bridge://error",
                                    format!("handshake_rejected:{peer_addr}:{e}"),
                                );
                            }
                        }
                    });
                }
                Err(e) => {
                    #[cfg(debug_assertions)]
                    eprintln!("[bridge-remote] accept loop exiting: {e}");
                    break;
                }
            }
        }
    });

    *state.listener_task.lock().await = Some(task);
    *listener_guard = Some(listener);
    *state.listen_addr.lock().await = Some(iface.to_string());
    let _ = app.emit("bridge://peer-status", "remote_listener:started");
    Ok(())
}

fn server_config_with_verifier(
    identity: &BridgeIdentity,
    verifier: Arc<PinnedSpkiVerifier>,
) -> Result<ServerConfig, String> {
    let cert = CertificateDer::from(identity.cert_der.clone());
    let key = PrivateKeyDer::try_from(identity.key_der.clone())
        .map_err(|e| format!("load private key: {e}"))?;
    ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| format!("tls config versions: {e}"))?
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![cert], key)
        .map_err(|e| format!("tls server config: {e}"))
}

/// Build a rustls `ServerConfig` with fail-closed SPKI-pinned mTLS (snapshot of the
/// registry — tests; the live listener shares `live_allowed` instead).
#[cfg(test)]
async fn build_server_config(
    identity: &BridgeIdentity,
    registry: Arc<Mutex<PeerRegistry>>,
) -> Result<ServerConfig, String> {
    let cert = CertificateDer::from(identity.cert_der.clone());
    let key = PrivateKeyDer::try_from(identity.key_der.clone())
        .map_err(|e| format!("load private key: {e}"))?;

    // Collect pinned SPKI hashes.
    let hashes: Vec<String> = {
        let reg = registry.lock().await;
        reg.peers.keys().cloned().collect()
    };

    let verifier = PinnedSpkiVerifier::new(hashes);

    let config =
        ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| format!("tls config versions: {e}"))?
            .with_client_cert_verifier(verifier)
            .with_single_cert(vec![cert], key)
            .map_err(|e| format!("tls server config: {e}"))?;

    Ok(config)
}

// ---------------------------------------------------------------------------
// Remote data channel (Faz 3) — receiving side
// ---------------------------------------------------------------------------

/// Handle one accepted, already-mTLS-verified remote data connection.
///
/// By the time this function runs, `PinnedSpkiVerifier::verify_client_cert`
/// has ALREADY fail-closed-rejected any unpinned/missing client cert at the
/// TLS handshake layer (tokio-rustls #83 enforced) — `peer_spki` here is a
/// cryptographically verified identity, never the self-reported `env.peer`.
///
/// Per frame:
///   - `Request` + `Question` → a chat message, delivered into a local Claude
///     session (bridge_mcp::on_inbound — size/rate limits, sanitising, routing).
///   - `Request` + Task/File → refused (remote execution is not exposed).
///   - `Control {op:"poll"}` → the messages queued for this peer (it is the
///     dialing side and cannot be dialed back).
/// One bad/unparseable frame closes only THIS connection, never the listener.
async fn handle_remote_data_connection<H: BridgeHost>(
    mut tls_stream: tokio_rustls::server::TlsStream<tokio::net::TcpStream>,
    peer_spki: String,
    app: H,
) {
    loop {
        let body = match read_raw_frame(&mut tls_stream).await {
            Ok(b) => b,
            Err(_) => break,
        };
        let env: Envelope = match serde_json::from_slice(&body) {
            Ok(e) => e,
            Err(_) => break, // one bad frame closes this connection, not the listener
        };

        let reply = |envelope_type: EnvelopeType, payload: serde_json::Value| Envelope {
            v: 1,
            envelope_type,
            id: env.id.clone(),
            peer: peer_spki.clone(),
            capability: env.capability.clone(),
            kind: env.kind.clone(),
            payload,
            stream: false,
            seq: 0,
            r#final: true,
            respond_inline: false,
        };

        let response = match env.envelope_type {
            EnvelopeType::Request if env.kind == BridgeKind::Question => {
                match crate::bridge_mcp::on_inbound(&app, &peer_spki, &env.payload).await {
                    Ok(status) => reply(
                        EnvelopeType::Response,
                        serde_json::json!({ "status": status }),
                    ),
                    Err(e) => reply(EnvelopeType::Error, serde_json::json!({ "error": e })),
                }
            }
            EnvelopeType::Request => reply(
                EnvelopeType::Error,
                serde_json::json!({ "error": "remote tasks and files are not accepted — send a message" }),
            ),
            EnvelopeType::Control
                if env.payload.get("op").and_then(|v| v.as_str()) == Some("poll") =>
            {
                let state = app.remote_state();
                let messages = state.chat.drain_outbox(&peer_spki);
                reply(
                    EnvelopeType::Response,
                    serde_json::json!({ "messages": messages }),
                )
            }
            _ => continue,
        };

        let resp_bytes = match serde_json::to_vec(&response) {
            Ok(b) => b,
            Err(_) => break,
        };
        if write_raw_frame(&mut tls_stream, &resp_bytes).await.is_err() {
            break;
        }
    }
}
/// Testable core of the receiving side: given a parsed `Request` envelope and
/// the TLS-verified sender identity, builds the `InboundRequest`, applies the
/// SAME approval gate as local (`required_approval`), stages it if needed,
/// enqueues into the broker queue, and returns the ack `Envelope` to send back.
///
/// Extracted from `handle_remote_data_connection` so tests can drive the exact
/// production enqueue path over a REAL socket without needing a Tauri
/// `AppHandle` (which cannot be constructed in unit tests — same constraint
/// documented in `bridge.rs`'s local contract tests).
#[cfg(test)]
async fn ingest_remote_request(
    env: Envelope,
    peer_spki: &str,
    inbound_tx: &mpsc::Sender<InboundRequest>,
    staged: &Arc<tokio::sync::Mutex<HashMap<String, InboundRequest>>>,
) -> Envelope {
    let approval = required_approval(&env);
    let req = InboundRequest {
        req_id: env.id.clone(),
        // SECURITY: verified TLS client identity, NOT env.peer (untrusted/self-reported).
        peer: peer_spki.to_string(),
        capability: env.capability.clone(),
        kind: env.kind.clone(),
        payload: env.payload.clone(),
        approval: approval.clone(),
    };

    if approval == BridgeApprovalState::PendingApproval {
        staged.lock().await.insert(env.id.clone(), req.clone());
    }

    // Bounded broker queue — same backpressure policy as local: drop + log on full.
    if inbound_tx.try_send(req).is_err() {
        #[cfg(debug_assertions)]
        eprintln!(
            "[bridge-remote] broker queue full; dropping request {} from {peer_spki}",
            env.id
        );
    }

    Envelope {
        v: 1,
        envelope_type: EnvelopeType::Response,
        id: env.id.clone(),
        peer: peer_spki.to_string(),
        capability: env.capability,
        kind: env.kind,
        payload: serde_json::json!({ "status": "queued", "approval": approval }),
        stream: false,
        seq: 0,
        r#final: true,
        respond_inline: false,
    }
}

// ---------------------------------------------------------------------------
// Tauri commands — pairing (AC-2-3)
// ---------------------------------------------------------------------------

pub async fn pair_invite_impl(state: &RemoteBridgeState) -> Result<serde_json::Value, String> {
    let (identity, _registry) = state.ensure_initialized().await?;

    let pin = generate_pin();
    let expires_ts = unix_now() + PIN_TTL.as_secs();

    // Store the PIN in managed state.
    // The SPAKE2 start_b state is NOT stored here because Spake2 state is neither
    // Clone nor Send.  It is created fresh inside `handle_pairing_connection` when
    // the dialer's TCP connection arrives — start_b is randomised each call, which
    // is correct: we create a fresh B-side state for each incoming pairing attempt.
    let active = ActivePin {
        pin: pin.clone(),
        created_at: Instant::now(),
        attempts: 0,
        used: false,
        spake2_outmsg: None, // populated by handle_pairing_connection on first connect
        pending_sas: None,
    };
    *state.active_pin.lock().await = Some(active);

    Ok(serde_json::json!({
        "pin": pin,
        "expires_at": expires_ts,
        "our_spki": identity.spki_hash,
    }))
}

/// Result of pre-flight port validation (surfaced in the Chat listen UI).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortCheck {
    /// The port is usable for listening (bindable now, or already ours).
    pub ok: bool,
    /// OUR pairing listener is already bound to this exact address.
    pub listening: bool,
    /// Echoed back so the UI can match the result to the field it validated.
    pub addr: String,
    /// Human-readable (Turkish) explanation for the status line.
    pub detail: String,
}

/// Pre-flight validation for the pairing listen address (IP:port the user
/// entered). Runs a throwaway `TcpListener::bind` probe — proves the IP is one
/// of THIS machine's addresses and the port is free — WITHOUT consuming the
/// single-use pairing listener's one accept. Never binds a wildcard.
///
/// NOTE: A successful bind proves LOCAL openability only. Whether a peer on the
/// network can actually reach it also depends on the router/firewall between
/// them — that cannot be proven from this host alone, so the UI must phrase the
/// success as "reachable by a peer on the same network", not a guarantee.
pub async fn bridge_check_port(
    addr: String,
    state: &RemoteBridgeState,
) -> Result<PortCheck, String> {
    let addr = addr.trim().to_string();

    // Address must parse and must not be a wildcard (0.0.0.0 / ::).
    if let Err(e) = assert_not_wildcard(&addr) {
        return Ok(PortCheck {
            ok: false,
            listening: false,
            addr,
            detail: format!("Invalid address: {e}"),
        });
    }

    // If our pairing listener is already bound here, the port IS open (ours).
    if let Some(l) = state.pairing_listener.lock().await.as_ref() {
        if let Ok(la) = l.local_addr() {
            if la.to_string() == addr {
                return Ok(PortCheck {
                    ok: true,
                    listening: true,
                    addr,
                    detail: "Listening — a peer on the same network can connect here".to_string(),
                });
            }
        }
    }

    // Probe: can we bind this address right now? (Pure, no shared state.)
    Ok(probe_port_bindable(&addr))
}

/// Pure bind-probe: assumes `addr` already passed `assert_not_wildcard`. Tries a
/// throwaway `TcpListener::bind`, drops it immediately, and classifies failures
/// into user-facing guidance. Extracted from `bridge_check_port` so it can be
/// unit-tested without a Tauri `State`.
fn probe_port_bindable(addr: &str) -> PortCheck {
    // Re-validated here too: a probe is a real bind, so it obeys the same rule.
    let bind_addr = match listen_socket_addr(addr) {
        Ok(a) => a,
        Err(e) => {
            return PortCheck {
                ok: false,
                listening: false,
                addr: addr.to_string(),
                detail: format!("Invalid address: {e}"),
            }
        }
    };
    match std::net::TcpListener::bind(bind_addr) {
        Ok(l) => {
            drop(l);
            PortCheck {
                ok: true,
                listening: false,
                addr: addr.to_string(),
                // Honest pre-flight wording: this only proves the port is bindable
                // right now. The authoritative "listening/reachable" state comes
                // from actually starting the listener (Accept connections).
                detail: "Pre-flight passed — port is currently available".to_string(),
            }
        }
        Err(e) => {
            use std::io::ErrorKind;
            let detail = match e.kind() {
                ErrorKind::AddrInUse => {
                    "Port is in use by another app on this machine — pick a different port"
                        .to_string()
                }
                ErrorKind::AddrNotAvailable => {
                    "This IP is not assigned to this machine — use the detected IP below"
                        .to_string()
                }
                ErrorKind::PermissionDenied => {
                    "Permission denied for this port (ports below 1024 need privileges) — pick a port \u{2265} 1024"
                        .to_string()
                }
                _ => format!("Could not open port: {e}"),
            };
            PortCheck {
                ok: false,
                listening: false,
                addr: addr.to_string(),
                detail,
            }
        }
    }
}

/// `state` must be the Tauri-managed instance (it lives for the whole process —
/// the spawned tasks below keep a pointer to it).
pub async fn pair_start_listener_impl<H: BridgeHost>(
    state: &RemoteBridgeState,
    pairing_iface: String,
    app: H,
) -> Result<(), String> {
    // Reject wildcard addresses; bind the validated address only.
    let pairing_bind = listen_socket_addr(&pairing_iface)?;

    // Refuse to open a second pairing listener.
    {
        let guard = state.pairing_listener.lock().await;
        if guard.is_some() {
            return Err("pairing listener already active".to_string());
        }
    }

    let (identity, _registry) = state.ensure_initialized().await?;

    // Build a ServerConfig that uses AnyCertVerifier (pairing-only).
    let pairing_server_config = build_pairing_server_config(&identity)?;
    let acceptor = TlsAcceptor::from(Arc::new(pairing_server_config));

    let listener = TcpListener::bind(pairing_bind)
        .await
        .map_err(|e| format!("bind pairing listener {pairing_iface}: {e}"))?;
    let listener = Arc::new(listener);

    {
        let mut guard = state.pairing_listener.lock().await;
        *guard = Some(listener.clone());
    }

    // Raw 'static pointer to the Tauri-managed state so the spawned accept +
    // watcher tasks can read LIVE state (not a stale snapshot). SAFETY:
    // RemoteBridgeState is managed by Tauri for the whole process lifetime, so
    // this pointer stays valid until exit. `usize` is Copy → both tasks capture it.
    let state_raw = state as *const RemoteBridgeState as usize;

    // Shared result channel: spawned task writes PairingResult; we read it to update state.
    let shared_result: Arc<Mutex<Option<PairingResult>>> = Arc::new(Mutex::new(None));
    let shared_result_task = shared_result.clone();

    let app_clone = app.clone();
    let state_identity = identity.clone();
    let listener_clone = listener.clone();
    let pairing_iface_clone = pairing_iface.clone();

    // Spawned task: accept exactly ONE pairing connection then self-terminate.
    let pairing_task = app.runtime().spawn(async move {
        let _ = app_clone
            .emit("bridge://pairing-status", "pairing_listener:started")
            .ok();

        // Every accepted connection is handled in its own task with its own timeouts (L12), so one
        // slow dialer never delays the next; failures count per IP and in total.
        let attempt_state_raw = state_raw;
        let attempt_identity = state_identity.clone();
        let attempt_acceptor = acceptor.clone();
        let outcome = pairing_accept_loop(
            || listener_clone.accept(),
            move |stream, peer_addr| {
                let acceptor = attempt_acceptor.clone();
                let identity = attempt_identity.clone();
                async move {
                    let tls_stream =
                        tokio::time::timeout(PAIRING_STEP_TIMEOUT, acceptor.accept(stream))
                            .await
                            .unwrap_or_else(|_| {
                                Err(std::io::Error::new(
                                    std::io::ErrorKind::TimedOut,
                                    "pairing TLS handshake timed out",
                                ))
                            })
                            .map_err(|e| format!("TLS handshake failed: {e}"))?;
                    // Read the armed PIN LIVE at accept time (the UI arms it after starting the listener).
                    // SAFETY: RemoteBridgeState is 'static (Tauri-managed).
                    let current_pin = {
                        let state_ref =
                            unsafe { &*(attempt_state_raw as *const RemoteBridgeState) };
                        state_ref.active_pin.lock().await.clone()
                    };
                    tokio::time::timeout(
                        PAIRING_CONN_TIMEOUT,
                        handle_pairing_connection(
                            tls_stream,
                            peer_addr.to_string(),
                            &identity,
                            current_pin,
                        ),
                    )
                    .await
                    .unwrap_or_else(|_| Err("pairing exchange timed out".to_string()))
                }
            },
            |peer_addr, e| {
                let _ = app_clone.emit("bridge://error", format!("pairing_failed:{peer_addr}:{e}"));
            },
        )
        .await;
        if let Some(result) = outcome {
            // Arm the confirmation BEFORE telling the UI: it may confirm the moment it hears the event.
            {
                // SAFETY: as above — the state outlives the process's tasks.
                let state_ref = unsafe { &*(state_raw as *const RemoteBridgeState) };
                let mut ap = state_ref.active_pin.lock().await;
                if let Some(active) = ap.as_mut() {
                    active.used = true;
                    active.pending_sas = Some(PendingSas {
                        sas: result.sas.clone(),
                        peer_spki: result.peer_spki.clone(),
                        peer_label: result.peer_label.clone(),
                        peer_addr: result.peer_addr.clone(),
                        we_dialed: false,
                        peer_key: result.peer_key,
                    });
                }
            }
            let _ = app_clone
                .emit(
                    "bridge://sas-compare",
                    serde_json::json!({
                        "sas": result.sas,
                        "peerSpki": result.peer_spki,
                        "peerAddr": result.peer_addr,
                    }),
                )
                .ok();
            *shared_result_task.lock().await = Some(result);
        }

        let _ = app_clone
            .emit("bridge://pairing-status", "pairing_listener:stopped")
            .ok();
    });

    // Keep the accept task handle so an explicit stop can abort it.
    *state.pairing_task.lock().await = Some(pairing_task);

    // Watcher task: waits for the pairing result then writes it into managed state.
    // Reuses `state_raw` (defined above) — the same 'static pointer pattern.
    tokio::spawn(async move {
        // Poll at 100 ms intervals; PIN TTL is 300 s → at most 3 000 polls.
        for _ in 0..3000 {
            tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
            let guard = shared_result.lock().await;
            if let Some(ref result) = *guard {
                // SAFETY: RemoteBridgeState is 'static (Tauri managed).
                let state_ref = unsafe { &*(state_raw as *const RemoteBridgeState) };
                let mut ap = state_ref.active_pin.lock().await;
                if let Some(active) = ap.as_mut() {
                    // The pending confirmation was armed by the accept task (before the event).
                    active.used = true;
                }
                // Pairing window closed (single-use).
                drop(guard);
                let state_ref2 = unsafe { &*(state_raw as *const RemoteBridgeState) };
                let mut pl = state_ref2.pairing_listener.lock().await;
                pl.take();
                return;
            }
        }
        // PIN expired with no dialer: close the pairing window instead of leaving
        // the socket parked in accept() indefinitely.
        let state_ref = unsafe { &*(state_raw as *const RemoteBridgeState) };
        if let Some(handle) = state_ref.pairing_task.lock().await.take() {
            handle.abort();
        }
        state_ref.pairing_listener.lock().await.take();
    });

    Ok(())
}

/// Stop the pairing listener and free its port — the counterpart to
/// `bridge_pair_start_listener` (the UI's "stop listening" path).
///
/// The accept task parks in `accept()` holding its own Arc clone of the
/// listener, so dropping the state's Arc alone can never close the socket. We
/// therefore `.abort()` the task first (which drops its clone), then take the
/// listener Arc and clear any armed PIN. Idempotent: a no-op when nothing is
/// listening. Verified by the OS releasing the TCP port after this returns.
pub async fn bridge_pair_stop_listener(state: &RemoteBridgeState) -> Result<(), String> {
    // Abort the parked accept task so it releases its listener Arc.
    if let Some(handle) = state.pairing_task.lock().await.take() {
        handle.abort();
    }
    // Drop the listener Arc → with the task's clone gone, the socket closes.
    state.pairing_listener.lock().await.take();
    // Clear any armed PIN so a fresh start re-arms cleanly.
    state.active_pin.lock().await.take();
    Ok(())
}

// ---------------------------------------------------------------------------
// Invitee-side pairing helpers
// ---------------------------------------------------------------------------

/// Result returned by `handle_pairing_connection` after a successful PAKE exchange.
#[derive(Debug, Clone)]
pub struct PairingResult {
    /// The SAS that the invitee derived — the human must compare this with the dialer's SAS.
    pub sas: String,
    /// SPKI hash of the dialer's cert (used to pin the peer on confirm).
    pub peer_spki: String,
    /// Human label — placeholder until the operator confirms/labels.
    pub peer_label: String,
    /// TCP address the dialer connected from.
    pub peer_addr: String,
    /// The dialer certificate's Ed25519 key.
    pub peer_key: Option<[u8; 32]>,
}

/// Build a TLS ServerConfig using AnyCertVerifier (pairing-only; does NOT pin certs).
fn build_pairing_server_config(identity: &BridgeIdentity) -> Result<ServerConfig, String> {
    let cert = CertificateDer::from(identity.cert_der.clone());
    let key = PrivateKeyDer::try_from(identity.key_der.clone())
        .map_err(|e| format!("load private key for pairing: {e}"))?;

    let verifier = Arc::new(AnyCertVerifier);
    let config =
        ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| format!("pairing tls versions: {e}"))?
            .with_client_cert_verifier(verifier)
            .with_single_cert(vec![cert], key)
            .map_err(|e| format!("pairing tls server config: {e}"))?;

    Ok(config)
}

/// Invitee-side pairing protocol handler.
///
/// Called for each incoming connection on the pairing listener.  Performs:
///   1. PIN validation (expired / locked / used → reject immediately).
///   2. Read `PakeInit` from the dialer; extract dialer cert SPKI.
///   3. `Spake2::start_b` with the PIN → fresh B-side state.
///   4. `finish(init.spake2_msg)` → session_key.
///   5. `derive_sas(session_key, our_spki, dialer_spki)` — canonical (sorted).
///   6. Send `PakeReply` with our cert + B-side outmsg.
///   7. Return `PairingResult` to the caller for human SAS comparison.
///
/// On PIN failure (wrong/expired/locked) the function returns an error without
/// completing PAKE; the connection is dropped.
/// Max time for the TLS handshake of one pairing connection.
/// Pairing accept loop (L12): each accepted connection runs `handle` in its own task, so a slow or
/// stalled dialer never delays another. A peer IP that failed 3 times is dropped at accept(); 20
/// failures in total, or an accept error, end the window. Returns the first successful pairing.
async fn pairing_accept_loop<L, LF, S, H, HF>(
    mut accept: L,
    handle: H,
    on_err: impl Fn(SocketAddr, &str),
) -> Option<PairingResult>
where
    L: FnMut() -> LF,
    LF: std::future::Future<Output = std::io::Result<(S, SocketAddr)>>,
    S: Send + 'static,
    H: Fn(S, SocketAddr) -> HF,
    HF: std::future::Future<Output = Result<PairingResult, String>> + Send + 'static,
{
    const MAX_BAD: u32 = 20;
    const MAX_IN_FLIGHT: usize = 32;
    let (tx, mut rx) =
        tokio::sync::mpsc::unbounded_channel::<(SocketAddr, Result<PairingResult, String>)>();
    // Dropping the set aborts attempts still in flight when the window ends.
    let mut tasks = tokio::task::JoinSet::new();
    let mut in_flight = 0usize;
    let mut bad = 0u32;
    let mut per_ip: HashMap<std::net::IpAddr, u32> = HashMap::new();
    loop {
        if bad >= MAX_BAD {
            return None;
        }
        tokio::select! {
            r = accept() => match r {
                Err(_) => return None,
                Ok((stream, addr)) => {
                    if per_ip.get(&addr.ip()).copied().unwrap_or(0) >= 3 || in_flight >= MAX_IN_FLIGHT {
                        drop(stream);
                        continue;
                    }
                    in_flight += 1;
                    let fut = handle(stream, addr);
                    let tx = tx.clone();
                    tasks.spawn(async move {
                        let mut settle = Settle { tx, addr, done: false };
                        let res = fut.await;
                        settle.done = true;
                        let _ = settle.tx.send((addr, res));
                    });
                }
            },
            Some((addr, res)) = rx.recv() => {
                in_flight -= 1;
                match res {
                    Ok(r) => return Some(r),
                    Err(e) => {
                        bad += 1;
                        *per_ip.entry(addr.ip()).or_default() += 1;
                        on_err(addr, &e);
                    }
                }
            }
        }
    }
}
/// Reports a failed attempt if the handler task dies (a panic) before it reports itself,
/// so its in-flight slot is always given back and the failure counts toward the window's limit.
struct Settle {
    tx: tokio::sync::mpsc::UnboundedSender<(SocketAddr, Result<PairingResult, String>)>,
    addr: SocketAddr,
    done: bool,
}

impl Drop for Settle {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.tx.send((self.addr, Err("pairing handler stopped unexpectedly".into())));
        }
    }
}

const PAIRING_STEP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Max time for the whole PAKE exchange on one pairing connection.
const PAIRING_CONN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

async fn handle_pairing_connection<S>(
    mut tls_stream: S,
    peer_addr: String,
    identity: &BridgeIdentity,
    active_pin: Option<ActivePin>,
) -> Result<PairingResult, String>
where
    S: AsyncReadExt + AsyncWriteExt + Unpin,
{
    // Gate: must have an armed, valid PIN.
    let active = active_pin.ok_or("no active PIN — call bridge_pair_invite first")?;
    if is_pin_expired(&active) {
        return Err("PIN expired".to_string());
    }
    if is_pin_locked_out(&active) {
        return Err("PIN locked out (too many attempts)".to_string());
    }
    if active.used {
        return Err("PIN already used (single-use)".to_string());
    }

    // Read PakeInit from the dialer.
    let init_bytes = read_raw_frame(&mut tls_stream).await?;
    let init: PakeInit =
        serde_json::from_slice(&init_bytes).map_err(|e| format!("parse PakeInit: {e}"))?;

    if init.wire_v != PAKE_WIRE_VERSION {
        return Err(format!(
            "PAKE wire version mismatch: got {}, expected {PAKE_WIRE_VERSION}",
            init.wire_v
        ));
    }

    // Extract dialer cert SPKI from PakeInit (the cert it sent in-band).
    let dialer_spki = compute_spki_hash_from_cert_der(&init.our_cert_der)?;

    // Run SPAKE2 B-side with the stored PIN.
    // start_b is randomised — state is held locally (non-Clone/Send).
    let (spake2_state, our_outmsg) = Spake2::<RistrettoGroup>::start_b(
        &Password::new(active.pin.as_bytes()),
        &Spake2Identity::new(b"dialer"),
        &Spake2Identity::new(b"invitee"),
    )
    .map_err(|e| format!("SPAKE2 start_b: {e}"))?;

    // Finish SPAKE2 with the dialer's message → session key.
    let session_key = spake2_state
        .finish(&init.spake2_msg)
        .map_err(|e| format!("SPAKE2 finish (invitee): {e}"))?;

    // Derive SAS (canonical: derive_sas sorts the two SPKIs internally).
    let sas = derive_sas(session_key.expose(), &identity.spki_hash, &dialer_spki);

    // Send PakeReply with our cert + B-side outmsg.
    let reply = PakeReply {
        wire_v: PAKE_WIRE_VERSION,
        spake2_msg: our_outmsg,
        our_cert_der: identity.cert_der.clone(),
    };
    let reply_bytes =
        serde_json::to_vec(&reply).map_err(|e| format!("serialize PakeReply: {e}"))?;
    write_raw_frame(&mut tls_stream, &reply_bytes).await?;

    Ok(PairingResult {
        sas,
        peer_spki: dialer_spki,
        peer_label: format!("peer@{peer_addr}"),
        peer_addr,
        peer_key: ed25519_key_from_cert(&init.our_cert_der),
    })
}

pub async fn pair_connect_impl(
    state: &RemoteBridgeState,
    addr: String,
    pin: String,
    label: String,
) -> Result<serde_json::Value, String> {
    let (identity, _registry) = state.ensure_initialized().await?;

    // Validate addr (must be parseable; not wildcard for good hygiene).
    SocketAddr::from_str(&addr).map_err(|_| format!("invalid peer address: {addr:?}"))?;

    // Generate SPAKE2 state for the dialer (we are "A" / client side).
    let password = Password::new(pin.as_bytes());
    let (spake2_state, our_outmsg) = Spake2::<RistrettoGroup>::start_a(
        &password,
        &Spake2Identity::new(b"dialer"),
        &Spake2Identity::new(b"invitee"),
    )
    .map_err(|e| format!("SPAKE2 start_a: {e}"))?;

    // Connect TCP.
    let tcp_stream = tokio::net::TcpStream::connect(&addr)
        .await
        .map_err(|e| format!("connect to {addr}: {e}"))?;

    // TLS client: present our cert; skip normal server cert verification
    // (we use PAKE + SAS to bootstrap trust; after SAS we pin the server SPKI).
    let client_cert = CertificateDer::from(identity.cert_der.clone());
    let client_key = PrivateKeyDer::try_from(identity.key_der.clone())
        .map_err(|e| format!("load client key: {e}"))?;

    let client_config = rustls::ClientConfig::builder_with_provider(
        rustls::crypto::ring::default_provider().into(),
    )
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(|e| format!("tls client versions: {e}"))?
    .dangerous()
    .with_custom_certificate_verifier(Arc::new(NoCertVerifier))
    .with_client_auth_cert(vec![client_cert], client_key)
    .map_err(|e| format!("tls client cert: {e}"))?;

    let connector = tokio_rustls::TlsConnector::from(Arc::new(client_config));
    let server_name = rustls::pki_types::ServerName::try_from("muya-bridge")
        .map_err(|e| format!("server name: {e}"))?;
    let mut tls_stream = connector
        .connect(server_name, tcp_stream)
        .await
        .map_err(|e| format!("TLS connect: {e}"))?;

    // Extract server cert SPKI from the TLS session.
    let peer_cert_der = {
        let conn = tls_stream.get_ref().1;
        let certs = conn
            .peer_certificates()
            .ok_or("no peer certificates in TLS handshake")?;
        certs
            .first()
            .ok_or("empty peer cert chain")?
            .clone()
            .to_vec()
    };
    let peer_spki = compute_spki_hash_from_cert_der(&peer_cert_der)?;

    // PAKE exchange: send our outmsg (with our cert), receive theirs.
    let init = PakeInit {
        wire_v: PAKE_WIRE_VERSION,
        spake2_msg: our_outmsg,
        our_cert_der: identity.cert_der.clone(),
    };
    let init_bytes = serde_json::to_vec(&init).map_err(|e| format!("serialize PakeInit: {e}"))?;
    write_raw_frame(&mut tls_stream, &init_bytes).await?;

    // If the peer drops here (no clean reply), it rejected the pairing before
    // replying — almost always: PIN wrong / expired / already used, or the peer
    // isn't accepting. Translate the raw TLS "unexpected EOF" into that.
    let reply_bytes = read_raw_frame(&mut tls_stream).await.map_err(|e| {
        format!(
            "Pairing rejected by the peer (the PIN may be wrong, expired, or already used, \
             or the peer isn't accepting connections). Ask the peer to enable \
             \"Accept connections\" and share a fresh PIN, then try again. [{e}]"
        )
    })?;
    let reply: PakeReply =
        serde_json::from_slice(&reply_bytes).map_err(|e| format!("parse PakeReply: {e}"))?;

    if reply.wire_v != PAKE_WIRE_VERSION {
        return Err(format!(
            "PAKE wire version mismatch: got {}, expected {PAKE_WIRE_VERSION}",
            reply.wire_v
        ));
    }

    // Complete SPAKE2 on dialer side.
    let session_key = spake2_state
        .finish(&reply.spake2_msg)
        .map_err(|e| format!("SPAKE2 finish: {e}"))?;

    // Derive SAS.
    let sas = derive_sas(session_key.expose(), &identity.spki_hash, &peer_spki);

    // Store pending SAS for human confirmation.
    let pending = PendingSas {
        sas: sas.clone(),
        peer_spki: peer_spki.clone(),
        peer_label: label.clone(),
        peer_addr: addr.clone(),
        we_dialed: true,
        peer_key: ed25519_key_from_cert(&peer_cert_der),
    };
    {
        let mut ap = state.active_pin.lock().await;
        if let Some(active) = ap.as_mut() {
            active.pending_sas = Some(pending);
        } else {
            *ap = Some(ActivePin {
                pin: String::new(),
                created_at: Instant::now(),
                attempts: 0,
                used: false,
                spake2_outmsg: None,
                pending_sas: Some(pending),
            });
        }
    }

    drop(tls_stream);

    Ok(serde_json::json!({
        "sas": sas,
        "peer_spki": peer_spki,
    }))
}

/// Human confirms (or rejects) the SAS. On confirm, pins the peer SPKI.
pub async fn bridge_pair_confirm_sas(
    peer_spki: String,
    sas_ok: bool,
    label: String,
    state: &RemoteBridgeState,
) -> Result<(), String> {
    {
        let ap = state.active_pin.lock().await;
        if let Some(p) = ap.as_ref().and_then(|a| a.pending_sas.as_ref()) {
            if sas_ok && p.peer_spki != peer_spki {
                return Err(format!(
                    "SPKI mismatch: expected {}, got {peer_spki}",
                    p.peer_spki
                ));
            }
        }
    }
    pair_confirm_impl(&state, sas_ok, None, Some(label))
        .await
        .map(|_| ())
}

/// Finish (or abort) the pending pairing. `their_sas`, when given, is the code the
/// OTHER machine shows: it must equal ours, or nothing is pinned. A wrong PIN does
/// not fail SPAKE2 itself — it yields different codes on the two sides — so this
/// comparison is what stops a stranger who connected to the pairing window.
/// Returns the pinned peer and whether we dialed it (it is the listening side).
pub async fn pair_confirm_impl(
    state: &RemoteBridgeState,
    accept: bool,
    their_sas: Option<&str>,
    label: Option<String>,
) -> Result<(PinnedPeer, bool), String> {
    pair_confirm_scoped(state, accept, their_sas, label, false).await
}

/// Capability a peer paired by an AGENT starts with: messaging only (no ssh_*, secrets,
/// open_session or keys on its behalf) until the operator widens it in Settings.
pub const AGENT_PAIRED_CAPABILITY: &str = "messaging";

pub fn capability_for_pairing(by_agent: bool) -> &'static str {
    if by_agent {
        AGENT_PAIRED_CAPABILITY
    } else {
        "research"
    }
}

/// [`pair_confirm_impl`] with the pairing origin: `by_agent` pins the minimal scope.
pub async fn pair_confirm_scoped(
    state: &RemoteBridgeState,
    accept: bool,
    their_sas: Option<&str>,
    label: Option<String>,
    by_agent: bool,
) -> Result<(PinnedPeer, bool), String> {
    let pending = {
        let mut ap = state.active_pin.lock().await;
        let active = ap.as_mut().ok_or("no pairing in progress")?;
        active
            .pending_sas
            .take()
            .ok_or("no pending pairing — the other side has not connected yet")?
    };
    if !accept {
        return Err("pairing rejected — no peer pinned".to_string());
    }
    if let Some(theirs) = their_sas {
        if !sas_matches(&pending.sas, theirs) {
            return Err(format!(
                "codes differ (ours {}, theirs {}) — pairing aborted, nothing pinned. \
                 Either the PIN was wrong or someone else connected; start over with a new invite.",
                pending.sas,
                theirs.trim()
            ));
        }
    }

    let (_identity, registry) = state.ensure_initialized().await?;
    let label = label
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| pending.peer_label.clone());
    // Pairing the same device again keeps its group membership, as long as the key is the one already stored.
    let new_key = pending.peer_key.map(|k| hex_encode(&k));
    let previous = registry.lock().await.get(&pending.peer_spki).cloned();
    let keeps_membership = previous.as_ref().is_some_and(|p| p.pub_key.is_none() || p.pub_key == new_key);
    let peer = PinnedPeer {
        schema_v: REGISTRY_SCHEMA_VERSION,
        spki_hash: pending.peer_spki.clone(),
        label,
        // Only the listening side's address can be dialed again; the dialer's is an
        // ephemeral source port.
        last_addr: pending.we_dialed.then(|| pending.peer_addr.clone()),
        paired_at: unix_now(),
        capability: capability_for_pairing(by_agent).to_string(),
        paired_by: if by_agent { "agent" } else { "operator" }.to_string(),
        pub_key: new_key.or_else(|| previous.as_ref().and_then(|p| p.pub_key.clone())),
        vault_sync: keeps_membership && previous.is_some_and(|p| p.vault_sync),
    };
    registry.lock().await.insert(peer.clone())?;
    state
        .live_allowed
        .lock()
        .unwrap()
        .insert(pending.peer_spki.clone());
    Ok((peer, pending.we_dialed))
}

/// Operator widening of an agent-paired peer (Settings): set its pinned capability.
pub async fn set_peer_capability(
    state: &RemoteBridgeState,
    spki_hash: &str,
    capability: &str,
) -> Result<(), String> {
    // "full" is the operator-facing name of the unrestricted pairing scope ("research").
    let capability = if capability == "full" { "research" } else { capability };
    if !matches!(capability, "messaging" | "research") {
        return Err("capability must be 'messaging' or 'full'".into());
    }
    let (_id, registry) = state.ensure_initialized().await?;
    let mut reg = registry.lock().await;
    let mut peer = reg.peers.get(spki_hash).cloned().ok_or("unknown peer")?;
    peer.capability = capability.to_string();
    reg.insert(peer)
}

/// Case/space-insensitive comparison of two short authentication strings.
pub fn sas_matches(ours: &str, theirs: &str) -> bool {
    let norm = |s: &str| {
        s.chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .collect::<String>()
            .to_ascii_uppercase()
    };
    !ours.is_empty() && norm(ours) == norm(theirs)
}

/// List all pinned peers.
pub async fn bridge_list_peers(state: &RemoteBridgeState) -> Result<Vec<PinnedPeer>, String> {
    let (_id, registry) = state.ensure_initialized().await?;
    let reg = registry.lock().await;
    Ok(reg.peers.values().cloned().collect())
}

/// Stores a pinned peer's Ed25519 key the first time a data connection shows its certificate (best effort).
async fn remember_peer_key(registry: &Mutex<PeerRegistry>, spki_hash: &str, cert_der: &[u8]) {
    let Some(key) = ed25519_key_from_cert(cert_der) else { return };
    if !key_matches_spki_hash(&key, spki_hash) {
        return;
    }
    let mut reg = registry.lock().await;
    let Some(mut peer) = reg.peers.get(spki_hash).cloned() else { return };
    if peer.pub_key.is_none() {
        peer.pub_key = Some(hex_encode(&key));
        let _ = reg.insert(peer);
    }
}

/// Switches vault sync on or off for a paired peer. Switching on needs the peer's key.
pub async fn set_peer_vault_sync(state: &RemoteBridgeState, spki_hash: &str, on: bool) -> Result<(), String> {
    let (_id, registry) = state.ensure_initialized().await?;
    let mut reg = registry.lock().await;
    let mut peer = reg.peers.get(spki_hash).cloned().ok_or("unknown peer")?;
    if on && peer.pub_key.is_none() {
        return Err("this peer's key is not known yet: connect once over the bridge, or pair again".into());
    }
    peer.vault_sync = on;
    reg.insert(peer)
}

/// A paired peer that is in the vault-sync group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncMember {
    pub spki_hash: String,
    pub label: String,
    pub pub_key: [u8; 32],
}

/// Peers switched on for sync whose stored key matches their pinned SPKI hash. Read live on every call.
pub async fn sync_members(state: &RemoteBridgeState) -> Vec<SyncMember> {
    let Ok((_id, registry)) = state.ensure_initialized().await else { return Vec::new() };
    let reg = registry.lock().await;
    let mut out: Vec<SyncMember> = reg
        .peers
        .values()
        .filter(|p| p.vault_sync)
        .filter_map(|p| {
            let key = hex_decode_32(p.pub_key.as_deref()?)?;
            key_matches_spki_hash(&key, &p.spki_hash).then(|| SyncMember {
                spki_hash: p.spki_hash.clone(),
                label: p.label.clone(),
                pub_key: key,
            })
        })
        .collect();
    out.sort_by(|a, b| a.spki_hash.cmp(&b.spki_hash));
    out
}

pub async fn revoke_impl(state: &RemoteBridgeState, spki_hash: &str) -> Result<(), String> {
    let (_id, registry) = state.ensure_initialized().await?;
    let result = registry.lock().await.remove(spki_hash);
    state.live_allowed.lock().unwrap().remove(spki_hash);
    state.chat.forget_peer(spki_hash);
    result
}

// ---------------------------------------------------------------------------
// Remote data channel (Faz 3) — sending side
// ---------------------------------------------------------------------------

/// A rustls `ServerCertVerifier` (client-side) that accepts ONLY a server cert
/// whose SPKI hash matches `expected_spki` — the specific pinned peer we
/// intended to dial.  This is the mutual-auth complement of
/// `PinnedSpkiVerifier` (which pins the CLIENT cert on the accepting side):
///   - accepting side verifies the dialer's client cert SPKI is in the registry;
///   - dialing side (here) verifies the acceptor's server cert SPKI is
///     EXACTLY the peer we looked up by SPKI hash before connecting.
///
/// This is NOT `NoCertVerifier` (which is scoped ONLY to first-pairing, where
/// trust is bootstrapped by PAKE + human SAS comparison instead of PKI).
/// Once a peer is pinned, every subsequent connection — both directions —
/// is cryptographically pinned to that exact SPKI.
#[derive(Debug)]
struct PinnedServerCertVerifier {
    expected_spki: String,
}

impl rustls::client::danger::ServerCertVerifier for PinnedServerCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let spki =
            compute_spki_hash_from_cert_der(end_entity.as_ref()).map_err(rustls::Error::General)?;
        if spki == self.expected_spki {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(format!(
                "server cert SPKI {spki} does not match pinned peer {}; refusing (possible MITM or stale last_addr)",
                self.expected_spki
            )))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General(
            "TLS 1.2 not permitted by bridge data-channel verifier".to_string(),
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Testable core of `bridge_remote_send` — takes a plain `&RemoteBridgeState`
/// instead of `State<'_, RemoteBridgeState>` so unit tests can drive it
/// directly (Tauri `State` cannot be constructed outside a running app,
/// same constraint documented throughout this module's other command tests).
pub async fn remote_send_impl(
    peer: String,
    kind: String,
    payload: serde_json::Value,
    state: &RemoteBridgeState,
) -> Result<String, String> {
    let kind_parsed: BridgeKind = serde_json::from_value(serde_json::Value::String(kind.clone()))
        .unwrap_or(BridgeKind::Unknown);
    if kind_parsed == BridgeKind::Unknown {
        return Err(format!("unknown kind: {kind}"));
    }
    let (req_id, mut tls_stream) =
        open_and_write(state, &peer, EnvelopeType::Request, kind_parsed, payload).await?;
    // Best-effort read of the ack response so delivery is confirmed; don't hang forever.
    let _ack = tokio::time::timeout(
        std::time::Duration::from_millis(1500),
        read_raw_frame(&mut tls_stream),
    )
    .await;
    Ok(req_id)
}

/// Send one envelope to a pinned peer and wait for its reply envelope.
pub async fn remote_exchange(
    state: &RemoteBridgeState,
    peer: &str,
    envelope_type: EnvelopeType,
    kind: BridgeKind,
    payload: serde_json::Value,
) -> Result<Envelope, String> {
    let (_req_id, mut tls_stream) =
        open_and_write(state, peer, envelope_type, kind, payload).await?;
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        read_raw_frame(&mut tls_stream),
    )
    .await
    .map_err(|_| format!("peer {peer} did not answer in time"))??;
    serde_json::from_slice(&body).map_err(|e| format!("bad reply from peer: {e}"))
}

/// Dial a pinned peer over mutually authenticated TLS 1.3 and write one envelope.
/// Fails closed if the peer is unknown/unpaired or has no known address — never
/// falls back to an unauthenticated path.
async fn open_and_write(
    state: &RemoteBridgeState,
    peer: &str,
    envelope_type: EnvelopeType,
    kind: BridgeKind,
    payload: serde_json::Value,
) -> Result<
    (
        String,
        tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
    ),
    String,
> {
    let (identity, registry) = state.ensure_initialized().await?;

    let pinned = {
        let reg = registry.lock().await;
        reg.get(peer)
            .cloned()
            .ok_or_else(|| format!("peer {peer} is not paired (unknown SPKI) — pair first"))?
    };
    let addr = pinned
        .last_addr
        .clone()
        .ok_or_else(|| format!("peer {peer} has no known address to dial"))?;

    let seq = state.seq.fetch_add(1, Ordering::Relaxed);
    let req_id = format!("remote-{seq}-{}", unix_now());

    let env = Envelope {
        v: 1,
        envelope_type,
        id: req_id.clone(),
        peer: identity.spki_hash.clone(),
        capability: crate::bridge::Capability::Research,
        kind,
        payload,
        stream: false,
        seq: seq as u32,
        r#final: true,
        respond_inline: false,
    };

    // TCP connect to the pinned peer's last known address.
    let tcp_stream = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::net::TcpStream::connect(&addr),
    )
    .await
    .map_err(|_| format!("connect to peer {peer} at {addr}: timed out"))?
    .map_err(|e| format!("connect to peer {peer} at {addr}: {e}"))?;

    // Mutual-auth TLS 1.3: present OUR identity cert (verified by the acceptor's
    // PinnedSpkiVerifier) AND verify the acceptor's server cert SPKI matches
    // EXACTLY the peer we intended to dial (PinnedServerCertVerifier above).
    // Deliberately NOT NoCertVerifier — that verifier is scoped to first-pairing
    // only, where PAKE + SAS bootstrap trust instead of PKI.
    let client_cert = CertificateDer::from(identity.cert_der.clone());
    let client_key = PrivateKeyDer::try_from(identity.key_der.clone())
        .map_err(|e| format!("load client key: {e}"))?;
    let verifier = Arc::new(PinnedServerCertVerifier {
        expected_spki: peer.to_string(),
    });
    let client_config = rustls::ClientConfig::builder_with_provider(
        rustls::crypto::ring::default_provider().into(),
    )
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(|e| format!("tls client versions: {e}"))?
    .dangerous()
    .with_custom_certificate_verifier(verifier)
    .with_client_auth_cert(vec![client_cert], client_key)
    .map_err(|e| format!("tls client cert: {e}"))?;

    let connector = tokio_rustls::TlsConnector::from(Arc::new(client_config));
    let server_name = rustls::pki_types::ServerName::try_from("muya-bridge")
        .map_err(|e| format!("server name: {e}"))?;
    let mut tls_stream = connector
        .connect(server_name, tcp_stream)
        .await
        .map_err(|e| format!("TLS connect to {peer} at {addr}: {e}"))?;

    let server_cert = tls_stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| c.as_ref().to_vec());
    if let Some(cert) = server_cert {
        remember_peer_key(&registry, peer, &cert).await;
    }

    let body = serde_json::to_vec(&env).map_err(|e| format!("serialize envelope: {e}"))?;
    write_raw_frame(&mut tls_stream, &body).await?;
    Ok((req_id, tls_stream))
}

// ---------------------------------------------------------------------------
// PIN helpers (exported for tests)
// ---------------------------------------------------------------------------

pub fn generate_pin() -> String {
    use rand::Rng;
    let mut rng = rand::rng();
    format!("{:08}", rng.random_range(0u32..100_000_000u32))
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Is the active PIN expired?
pub fn is_pin_expired(pin: &ActivePin) -> bool {
    pin.created_at.elapsed() >= PIN_TTL
}

/// Is the active PIN locked out (too many failed attempts)?
pub fn is_pin_locked_out(pin: &ActivePin) -> bool {
    pin.attempts >= PIN_MAX_ATTEMPTS
}

/// Validate an active PIN against the provided string.
/// Returns error if: expired, locked out, already used, wrong value.
pub fn validate_pin(active: &mut ActivePin, attempt: &str) -> Result<(), String> {
    if is_pin_expired(active) {
        return Err("PIN expired".to_string());
    }
    if is_pin_locked_out(active) {
        return Err("PIN locked out (too many attempts)".to_string());
    }
    if active.used {
        return Err("PIN already used (single-use)".to_string());
    }
    if active.pin != attempt {
        active.attempts += 1;
        return Err(format!(
            "wrong PIN ({} of {} attempts)",
            active.attempts, PIN_MAX_ATTEMPTS
        ));
    }
    active.used = true;
    Ok(())
}

// ---------------------------------------------------------------------------
// Raw TCP frame helpers (for PAKE exchange over TLS stream)
// ---------------------------------------------------------------------------

async fn write_raw_frame<S: AsyncWriteExt + Unpin>(
    stream: &mut S,
    body: &[u8],
) -> Result<(), String> {
    if body.len() > MAX_FRAME_BYTES {
        return Err(format!("frame too large: {}", body.len()));
    }
    let len = body.len() as u32;
    stream
        .write_all(&len.to_be_bytes())
        .await
        .map_err(|e| format!("write frame len: {e}"))?;
    stream
        .write_all(body)
        .await
        .map_err(|e| format!("write frame body: {e}"))?;
    Ok(())
}

async fn read_raw_frame<S: AsyncReadExt + Unpin>(stream: &mut S) -> Result<Vec<u8>, String> {
    let mut len_buf = [0u8; 4];
    stream
        .read_exact(&mut len_buf)
        .await
        .map_err(|e| format!("read frame len: {e}"))?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(format!(
            "frame too large: {len} bytes (max {MAX_FRAME_BYTES})"
        ));
    }
    let mut body = vec![0u8; len];
    stream
        .read_exact(&mut body)
        .await
        .map_err(|e| format!("read frame body: {e}"))?;
    Ok(body)
}

// ---------------------------------------------------------------------------
// NoCertVerifier — used ONLY during initial PAKE pairing.
// After SAS confirmation, the peer is pinned and PinnedSpkiVerifier takes over
// for all subsequent connections.
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct NoCertVerifier;

impl rustls::client::danger::ServerCertVerifier for NoCertVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        // During PAKE pairing we defer cert trust to the PAKE + SAS mechanism.
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 not permitted".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod scope_tests {
    use super::*;
    #[test]
    fn agent_paired_peers_get_messaging_scope() {
        assert_eq!(capability_for_pairing(true), "messaging");
        assert_eq!(capability_for_pairing(false), "research");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    // -------------------------------------------------------------------------
    // AC-2-1: Identity keypair generation, persistence, SPKI stability.
    // -------------------------------------------------------------------------

    #[test]
    fn ac2_1_identity_generate_and_persist() {
        let dir = TempDir::new().expect("tmpdir");
        let dir_path = dir.path().to_path_buf();

        // Generate.
        let id1 = BridgeIdentity::load_or_generate(&dir_path).expect("generate");
        assert!(!id1.cert_der.is_empty(), "cert_der must not be empty");
        assert!(!id1.key_der.is_empty(), "key_der must not be empty");
        assert_eq!(id1.spki_hash.len(), 64, "SPKI hash must be 64 hex chars");

        // Check file permissions.
        let cert_meta = fs::metadata(dir_path.join("identity_cert.pem")).expect("cert meta");
        let key_meta = fs::metadata(dir_path.join("identity_key.pem")).expect("key meta");
        assert_eq!(
            cert_meta.permissions().mode() & 0o777,
            0o600,
            "cert pem must be 0600"
        );
        assert_eq!(
            key_meta.permissions().mode() & 0o777,
            0o600,
            "key pem must be 0600"
        );

        // Reload — SPKI hash must be stable.
        let id2 = BridgeIdentity::load_or_generate(&dir_path).expect("reload");
        assert_eq!(
            id1.spki_hash, id2.spki_hash,
            "SPKI hash must be stable across reload"
        );
        assert_eq!(
            id1.cert_der, id2.cert_der,
            "cert DER must be identical across reload"
        );
    }

    #[test]
    fn ac2_1_spki_hash_stable_multiple_reloads() {
        let dir = TempDir::new().expect("tmpdir");
        let dir_path = dir.path().to_path_buf();
        let id1 = BridgeIdentity::load_or_generate(&dir_path).expect("gen");
        let id2 = BridgeIdentity::load_or_generate(&dir_path).expect("reload-1");
        let id3 = BridgeIdentity::load_or_generate(&dir_path).expect("reload-2");
        assert_eq!(id1.spki_hash, id2.spki_hash);
        assert_eq!(id2.spki_hash, id3.spki_hash);
    }

    #[test]
    fn ac2_1_cert_file_mode_0600() {
        let dir = TempDir::new().expect("tmpdir");
        let _id = BridgeIdentity::load_or_generate(&dir.path().to_path_buf()).expect("gen");
        let meta = fs::metadata(dir.path().join("identity_key.pem")).expect("meta");
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }

    // -------------------------------------------------------------------------
    // AC-2-2: Wildcard address rejection.
    // -------------------------------------------------------------------------

    #[test]
    fn ac2_2_wildcard_0000_rejected() {
        let err = assert_not_wildcard("0.0.0.0:9876").unwrap_err();
        assert!(
            err.contains("wildcard") || err.contains("SECURITY"),
            "expected security error, got: {err}"
        );
    }

    #[test]
    fn wildcard_in_every_spelling_and_non_unicast_rejected() {
        for bad in [
            "0.0.0.0:9876",
            "[::]:9876",
            "[::ffff:0.0.0.0]:9876",
            "[0:0:0:0:0:0:0:0]:1",
            " 0.0.0.0:1 ",
            "255.255.255.255:9876",
            "224.0.0.1:9876",
            "[ff02::1]:9876",
        ] {
            assert!(listen_socket_addr(bad).is_err(), "{bad} must be refused");
            assert!(
                probe_port_bindable(bad).ok == false,
                "{bad} must not be probed"
            );
        }
        for bad in ["localhost:9876", "0:9876", "example.com:1", "9876"] {
            assert!(
                listen_socket_addr(bad).is_err(),
                "{bad}: only literal IP:port"
            );
        }
        assert_eq!(
            listen_socket_addr("[::ffff:192.168.1.5]:9876")
                .unwrap()
                .to_string(),
            "192.168.1.5:9876"
        );
        assert_eq!(
            listen_socket_addr("127.0.0.1:9876").unwrap().to_string(),
            "127.0.0.1:9876"
        );
    }

    #[test]
    fn ac2_2_wildcard_ipv6_rejected() {
        let err = assert_not_wildcard("[::]:9876").unwrap_err();
        assert!(
            err.contains("wildcard") || err.contains("SECURITY"),
            "expected security error, got: {err}"
        );
    }

    #[test]
    fn ac2_2_specific_iface_accepted() {
        assert_not_wildcard("192.168.1.5:9876").expect("specific iface must be accepted");
        assert_not_wildcard("127.0.0.1:9876").expect("loopback must be accepted (for testing)");
        assert_not_wildcard("[::1]:9876").expect("ipv6 loopback must be accepted");
    }

    /// L12: a dialer that connects first and stalls must not delay the one that follows.
    #[tokio::test]
    async fn slow_dialer_does_not_block_pairing_accept() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let stalled = tokio::net::TcpStream::connect(addr).await.unwrap(); // first: never sends
        let good = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
            c.write_all(b"hi").await.unwrap();
            c
        });
        let started = Instant::now();
        let out = tokio::time::timeout(
            Duration::from_secs(5),
            pairing_accept_loop(
                || l.accept(),
                |mut s: tokio::net::TcpStream, a| async move {
                    let mut b = [0u8; 2];
                    // A stalled dialer waits here for a long time; the good one returns at once.
                    tokio::time::timeout(Duration::from_secs(30), s.read_exact(&mut b))
                        .await
                        .map_err(|_| "timed out".to_string())?
                        .map_err(|e| e.to_string())?;
                    Ok(PairingResult {
                        sas: "s".into(),
                        peer_spki: "p".into(),
                        peer_label: "l".into(),
                        peer_addr: a.to_string(),
                        peer_key: None,
                    })
                },
                |_, _| {},
            ),
        )
        .await
        .expect("a stalled dialer blocked the accept loop");
        assert!(out.is_some());
        assert!(started.elapsed() < Duration::from_secs(3));
        drop(stalled);
        drop(good);
    }

    #[test]
    fn ac2_2_invalid_addr_rejected() {
        let err = assert_not_wildcard("not_an_addr").unwrap_err();
        assert!(err.contains("invalid address"), "got: {err}");
    }

    // -------------------------------------------------------------------------
    // Port pre-flight validation (bridge_check_port core).
    // -------------------------------------------------------------------------

    #[test]
    fn check_port_free_loopback_is_ok() {
        // Port 0 = OS picks a free port → always bindable.
        let r = probe_port_bindable("127.0.0.1:0");
        assert!(r.ok, "a free port must probe ok: {}", r.detail);
        assert!(!r.listening);
    }

    #[test]
    fn check_port_in_use_reports_conflict() {
        // Hold a port, then probe the SAME address → AddrInUse guidance.
        let held = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = held.local_addr().expect("addr").to_string();
        let r = probe_port_bindable(&addr);
        assert!(!r.ok, "an in-use port must not be ok");
        assert!(
            r.detail.contains("in use"),
            "expected in-use guidance, got: {}",
            r.detail
        );
    }

    #[test]
    fn check_port_wrong_ip_not_available() {
        // 192.0.2.0/24 (TEST-NET-1, RFC 5737) is never a local interface.
        let r = probe_port_bindable("192.0.2.1:7420");
        assert!(!r.ok, "an unassigned IP must not be bindable");
        assert!(
            r.detail.contains("not assigned") || r.detail.contains("Could not open"),
            "expected not-available guidance, got: {}",
            r.detail
        );
    }

    /// Stop mechanism: a parked `accept()` task holding an Arc clone must be
    /// ABORTED for the port to free — dropping the state Arc alone deadlocks
    /// against the parked task. This mirrors what bridge_pair_stop_listener does
    /// and proves the port is reusable afterwards. (Regression for the
    /// "listener stays bound after stop" bug.)
    #[tokio::test]
    async fn pairing_listener_abort_frees_port() {
        let listener = Arc::new(TcpListener::bind("127.0.0.1:0").await.expect("bind"));
        let addr = listener.local_addr().expect("addr");
        let task_listener = listener.clone();
        // Park in accept() holding its own Arc — same shape as the real task.
        let task = tokio::spawn(async move {
            let _ = task_listener.accept().await;
        });

        // Sanity: the port is in use while the listener lives.
        assert!(
            std::net::TcpListener::bind(addr).is_err(),
            "port must be occupied while listening"
        );

        // Stop the way bridge_pair_stop_listener does: abort task, drop Arc.
        task.abort();
        let _ = task.await; // let the abort settle
        drop(listener);

        // The OS should now let us re-bind the exact same address.
        let mut freed = false;
        for _ in 0..50 {
            if std::net::TcpListener::bind(addr).is_ok() {
                freed = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(freed, "port must be released after abort+drop (stop)");
    }

    // -------------------------------------------------------------------------
    // AC-2-3: SPAKE2 PAKE — correct PIN → shared key; wrong PIN → fail.
    // -------------------------------------------------------------------------

    #[test]
    fn ac2_3_spake2_correct_pin_succeeds() {
        let pin = b"12345678";
        let (state_a, msg_a) = Spake2::<RistrettoGroup>::start_a(
            &Password::new(pin),
            &Spake2Identity::new(b"dialer"),
            &Spake2Identity::new(b"invitee"),
        )
        .expect("start_a");
        let (state_b, msg_b) = Spake2::<RistrettoGroup>::start_b(
            &Password::new(pin),
            &Spake2Identity::new(b"dialer"),
            &Spake2Identity::new(b"invitee"),
        )
        .expect("start_b");

        let key_a = state_a.finish(&msg_b).expect("finish_a");
        let key_b = state_b.finish(&msg_a).expect("finish_b");
        assert_eq!(
            key_a.expose(),
            key_b.expose(),
            "both sides must derive the same session key"
        );
        assert!(!key_a.expose().is_empty(), "session key must not be empty");
    }

    #[test]
    fn ac2_3_spake2_wrong_pin_fails() {
        let pin_a = b"12345678";
        let pin_b = b"99999999"; // wrong
        let (state_a, msg_a) = Spake2::<RistrettoGroup>::start_a(
            &Password::new(pin_a),
            &Spake2Identity::new(b"dialer"),
            &Spake2Identity::new(b"invitee"),
        )
        .expect("start_a");
        let (state_b, msg_b) = Spake2::<RistrettoGroup>::start_b(
            &Password::new(pin_b),
            &Spake2Identity::new(b"dialer"),
            &Spake2Identity::new(b"invitee"),
        )
        .expect("start_b");

        let key_a = state_a.finish(&msg_b).expect("finish_a");
        let key_b = state_b.finish(&msg_a).expect("finish_b");
        // Keys diverge — SAS derived from them will differ → pairing fails.
        assert_ne!(
            key_a.expose(),
            key_b.expose(),
            "wrong PIN must produce divergent keys (SAS mismatch → pairing fails)"
        );
    }

    // -------------------------------------------------------------------------
    // AC-2-3: SAS derivation — MITM simulation (different cert → SAS mismatch).
    // -------------------------------------------------------------------------

    #[test]
    fn ac2_3_sas_mitm_cert_mismatch() {
        let pin = b"12345678";
        let session_key = {
            let (state_a, msg_a) = Spake2::<RistrettoGroup>::start_a(
                &Password::new(pin),
                &Spake2Identity::new(b"dialer"),
                &Spake2Identity::new(b"invitee"),
            )
            .expect("start_a");
            let (state_b, msg_b) = Spake2::<RistrettoGroup>::start_b(
                &Password::new(pin),
                &Spake2Identity::new(b"dialer"),
                &Spake2Identity::new(b"invitee"),
            )
            .expect("start_b");
            let ka = state_a.finish(&msg_b).expect("finish_a");
            let _kb = state_b.finish(&msg_a).expect("finish_b");
            ka
        };

        let our_spki = "aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111";
        let real_peer_spki = "bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222";
        let mitm_spki = "cccc3333cccc3333cccc3333cccc3333cccc3333cccc3333cccc3333cccc3333";

        let sas_real = derive_sas(session_key.expose(), our_spki, real_peer_spki);
        let sas_mitm = derive_sas(session_key.expose(), our_spki, mitm_spki);

        assert_ne!(
            sas_real, sas_mitm,
            "MITM cert → SAS must differ (human detects mismatch)"
        );
    }

    #[test]
    fn ac2_3_sas_correct_pairing_matches() {
        let session_key = [0xABu8; 32];
        let our = "spki_ours_hex";
        let peer = "spki_peer_hex";
        let sas1 = derive_sas(&session_key, our, peer);
        let sas2 = derive_sas(&session_key, our, peer);
        assert_eq!(sas1, sas2, "SAS must be deterministic");
        assert_eq!(sas1.len(), 6, "SAS must be 6 chars");
    }

    // -------------------------------------------------------------------------
    // AC-2-4: Custom verifier — pinned accepts, unpinned/no-cert rejects.
    // -------------------------------------------------------------------------

    #[test]
    fn ac2_4_pinned_verifier_accepts_known_hash() {
        let verifier = PinnedSpkiVerifier::new(vec!["abcd1234".to_string()]);
        assert!(verifier.allowed.lock().unwrap().contains("abcd1234"));
    }

    #[test]
    fn ac2_4_pinned_verifier_rejects_unknown_hash() {
        let verifier = PinnedSpkiVerifier::new(vec!["known_hash".to_string()]);
        let allowed = verifier.allowed.lock().unwrap();
        assert!(
            !allowed.contains("unknown_hash"),
            "unknown SPKI must not be in set"
        );
    }

    #[test]
    fn ac2_4_client_auth_mandatory() {
        // Verifier must set client_auth_mandatory = true (no-cert → reject).
        let verifier = PinnedSpkiVerifier::new(vec![]);
        assert!(
            verifier.client_auth_mandatory(),
            "client_auth_mandatory must be true (fail-closed for no-cert)"
        );
    }

    // -------------------------------------------------------------------------
    // AC-2-5: PIN TTL, single-use, attempt lockout.
    // -------------------------------------------------------------------------

    #[test]
    fn ac2_5_pin_ttl_expiry() {
        let pin = ActivePin {
            pin: "12345678".to_string(),
            created_at: Instant::now() - PIN_TTL - Duration::from_secs(1),
            attempts: 0,
            used: false,
            spake2_outmsg: None,
            pending_sas: None,
        };
        assert!(is_pin_expired(&pin), "is_pin_expired must return true");
    }

    #[test]
    fn ac2_5_pin_not_expired_within_ttl() {
        let pin = ActivePin {
            pin: "12345678".to_string(),
            created_at: Instant::now(),
            attempts: 0,
            used: false,
            spake2_outmsg: None,
            pending_sas: None,
        };
        assert!(!is_pin_expired(&pin), "fresh PIN must not be expired");
    }

    #[test]
    fn ac2_5_pin_single_use() {
        let mut pin = ActivePin {
            pin: "12345678".to_string(),
            created_at: Instant::now(),
            attempts: 0,
            used: false,
            spake2_outmsg: None,
            pending_sas: None,
        };
        assert!(!pin.used);
        pin.used = true;
        assert!(pin.used, "PIN must be marked used after single use");
        // validate_pin on used pin returns error.
        let err = validate_pin(&mut pin, "12345678").unwrap_err();
        assert!(err.contains("already used"), "got: {err}");
    }

    #[test]
    fn ac2_5_attempt_lockout() {
        let pin = ActivePin {
            pin: "12345678".to_string(),
            created_at: Instant::now(),
            attempts: PIN_MAX_ATTEMPTS,
            used: false,
            spake2_outmsg: None,
            pending_sas: None,
        };
        assert!(
            is_pin_locked_out(&pin),
            "must be locked out at max attempts"
        );
        // Below max: not locked.
        let pin2 = ActivePin {
            attempts: PIN_MAX_ATTEMPTS - 1,
            ..pin
        };
        assert!(
            !is_pin_locked_out(&pin2),
            "must NOT be locked out below max attempts"
        );
    }

    #[test]
    fn ac2_5_validate_pin_increments_attempts_on_wrong() {
        let mut pin = ActivePin {
            pin: "12345678".to_string(),
            created_at: Instant::now(),
            attempts: 0,
            used: false,
            spake2_outmsg: None,
            pending_sas: None,
        };
        let _ = validate_pin(&mut pin, "00000000"); // wrong
        assert_eq!(pin.attempts, 1);
        let _ = validate_pin(&mut pin, "11111111"); // wrong again
        assert_eq!(pin.attempts, 2);
    }

    #[test]
    fn ac2_5_reconnect_verifies_via_registry() {
        let dir = TempDir::new().expect("tmpdir");
        let dir_path = dir.path().to_path_buf();
        let mut reg = PeerRegistry::load_or_create(&dir_path).expect("registry");

        let spki = "deadbeef".to_string();
        let peer = PinnedPeer {
            schema_v: REGISTRY_SCHEMA_VERSION,
            paired_by: "operator".into(),
            spki_hash: spki.clone(),
            label: "test-peer".to_string(),
            last_addr: Some("192.168.1.10:9876".to_string()),
            paired_at: unix_now(),
            capability: "research".to_string(),
            pub_key: None,
            vault_sync: false,
        };
        reg.insert(peer).expect("insert");
        assert!(reg.is_pinned(&spki), "peer must be pinned after insert");

        // Reload registry from disk — simulates reconnect.
        let reg2 = PeerRegistry::load_or_create(&dir_path).expect("reload");
        assert!(
            reg2.is_pinned(&spki),
            "peer must still be pinned after registry reload (reconnect)"
        );
    }

    // -------------------------------------------------------------------------
    // End-to-end SPAKE2 pairing simulation (correct PIN → both pin each other).
    // -------------------------------------------------------------------------

    #[test]
    fn ac2_5_end_to_end_pairing_correct_pin() {
        let dir_a = TempDir::new().expect("tmpdir_a");
        let dir_b = TempDir::new().expect("tmpdir_b");

        let id_a = BridgeIdentity::load_or_generate(&dir_a.path().to_path_buf()).expect("gen_a");
        let id_b = BridgeIdentity::load_or_generate(&dir_b.path().to_path_buf()).expect("gen_b");

        let pin = b"87654321";

        // Invitee (B) generates SPAKE2 state.
        let (state_b, msg_b) = Spake2::<RistrettoGroup>::start_b(
            &Password::new(pin),
            &Spake2Identity::new(b"dialer"),
            &Spake2Identity::new(b"invitee"),
        )
        .expect("start_b");

        // Dialer (A) generates SPAKE2 state.
        let (state_a, msg_a) = Spake2::<RistrettoGroup>::start_a(
            &Password::new(pin),
            &Spake2Identity::new(b"dialer"),
            &Spake2Identity::new(b"invitee"),
        )
        .expect("start_a");

        // Exchange messages.
        let key_a = state_a.finish(&msg_b).expect("finish_a");
        let key_b = state_b.finish(&msg_a).expect("finish_b");
        assert_eq!(key_a.expose(), key_b.expose(), "session keys must match");

        // SAS derivation from each side's perspective.
        // derive_sas is canonical (sorts SPKIs internally) — both calls MUST match.
        let sas_a = derive_sas(key_a.expose(), &id_a.spki_hash, &id_b.spki_hash);
        let sas_b = derive_sas(key_b.expose(), &id_b.spki_hash, &id_a.spki_hash);
        assert_eq!(sas_a.len(), 6);
        assert_eq!(sas_b.len(), 6);
        assert_eq!(
            sas_a, sas_b,
            "SAS MUST be identical on both sides (canonical ordering)"
        );

        // Both pin each other.
        let mut reg_a = PeerRegistry::load_or_create(&dir_a.path().to_path_buf()).expect("reg_a");
        let mut reg_b = PeerRegistry::load_or_create(&dir_b.path().to_path_buf()).expect("reg_b");

        reg_a
            .insert(PinnedPeer {
                schema_v: REGISTRY_SCHEMA_VERSION,
                paired_by: "operator".into(),
                spki_hash: id_b.spki_hash.clone(),
                label: "peer-b".to_string(),
                last_addr: None,
                paired_at: unix_now(),
                capability: "research".to_string(),
                pub_key: None,
                vault_sync: false,
            })
            .expect("pin b in a");

        reg_b
            .insert(PinnedPeer {
                schema_v: REGISTRY_SCHEMA_VERSION,
                paired_by: "operator".into(),
                spki_hash: id_a.spki_hash.clone(),
                label: "peer-a".to_string(),
                last_addr: None,
                paired_at: unix_now(),
                capability: "research".to_string(),
                pub_key: None,
                vault_sync: false,
            })
            .expect("pin a in b");

        assert!(reg_a.is_pinned(&id_b.spki_hash), "A must have pinned B");
        assert!(reg_b.is_pinned(&id_a.spki_hash), "B must have pinned A");
    }

    #[test]
    fn ac2_5_end_to_end_wrong_pin_sas_mismatch() {
        let dir_a = TempDir::new().expect("tmpdir_a");
        let dir_b = TempDir::new().expect("tmpdir_b");

        let id_a = BridgeIdentity::load_or_generate(&dir_a.path().to_path_buf()).expect("gen_a");
        let id_b = BridgeIdentity::load_or_generate(&dir_b.path().to_path_buf()).expect("gen_b");

        let pin_a = b"11111111";
        let pin_b = b"22222222"; // wrong PIN

        let (state_a, msg_a) = Spake2::<RistrettoGroup>::start_a(
            &Password::new(pin_a),
            &Spake2Identity::new(b"dialer"),
            &Spake2Identity::new(b"invitee"),
        )
        .expect("start_a");
        let (state_b, msg_b) = Spake2::<RistrettoGroup>::start_b(
            &Password::new(pin_b),
            &Spake2Identity::new(b"dialer"),
            &Spake2Identity::new(b"invitee"),
        )
        .expect("start_b");

        let key_a = state_a.finish(&msg_b).expect("finish_a");
        let key_b = state_b.finish(&msg_a).expect("finish_b");
        assert_ne!(key_a.expose(), key_b.expose(), "wrong PIN → keys diverge");

        let sas_a = derive_sas(key_a.expose(), &id_a.spki_hash, &id_b.spki_hash);
        let sas_b = derive_sas(key_b.expose(), &id_b.spki_hash, &id_a.spki_hash);
        assert_ne!(
            sas_a, sas_b,
            "wrong PIN → divergent SAS → pairing must fail"
        );
    }

    // -------------------------------------------------------------------------
    // AC-2-3 REAL SOCKET TESTS — invitee side wired, not simulated.
    //
    // These tests exercise handle_pairing_connection over an in-process
    // tokio::io::duplex pipe (no TLS overhead; tests the PAKE protocol layer).
    // The full TLS socket test exercises the pairing listener end-to-end.
    // -------------------------------------------------------------------------

    /// Helper: run a complete dialer↔invitee PAKE exchange over a duplex pipe.
    /// Returns (invitee_result, dialer_sas) so callers can assert equality.
    async fn run_pake_over_pipe(
        dialer_id: &BridgeIdentity,
        invitee_id: &BridgeIdentity,
        dialer_pin: &str,
        invitee_pin: &str,
    ) -> (Result<PairingResult, String>, String) {
        // Create in-memory bidirectional pipe.
        let (dialer_half, invitee_half) = tokio::io::duplex(65536);
        let (mut dialer_stream, mut invitee_stream) = (dialer_half, invitee_half);

        let dialer_id_clone = dialer_id.clone();
        let invitee_id_clone = invitee_id.clone();
        let dialer_pin_s = dialer_pin.to_string();
        let invitee_pin_s = invitee_pin.to_string();

        // Arm invitee's active_pin.
        let active_pin = ActivePin {
            pin: invitee_pin_s.clone(),
            created_at: Instant::now(),
            attempts: 0,
            used: false,
            spake2_outmsg: None,
            pending_sas: None,
        };

        // Run dialer in a task.
        let dialer_task = tokio::spawn(async move {
            let password = Password::new(dialer_pin_s.as_bytes());
            let (spake2_state, our_outmsg) = Spake2::<RistrettoGroup>::start_a(
                &password,
                &Spake2Identity::new(b"dialer"),
                &Spake2Identity::new(b"invitee"),
            )
            .expect("dialer start_a");

            let init = PakeInit {
                wire_v: PAKE_WIRE_VERSION,
                spake2_msg: our_outmsg,
                our_cert_der: dialer_id_clone.cert_der.clone(),
            };
            let init_bytes = serde_json::to_vec(&init).expect("serialize init");
            write_raw_frame(&mut dialer_stream, &init_bytes)
                .await
                .expect("write init");

            let reply_bytes = read_raw_frame(&mut dialer_stream)
                .await
                .expect("read reply");
            let reply: PakeReply = serde_json::from_slice(&reply_bytes).expect("parse reply");
            let session_key = spake2_state
                .finish(&reply.spake2_msg)
                .expect("dialer finish");
            let peer_spki =
                compute_spki_hash_from_cert_der(&reply.our_cert_der).expect("dialer peer spki");
            derive_sas(session_key.expose(), &dialer_id_clone.spki_hash, &peer_spki)
        });

        // Run invitee protocol handler.
        let invitee_result = handle_pairing_connection(
            invitee_stream,
            "127.0.0.1:0".to_string(),
            &invitee_id_clone,
            Some(active_pin),
        )
        .await;

        let dialer_sas = dialer_task.await.expect("dialer task");
        (invitee_result, dialer_sas)
    }

    #[tokio::test]
    async fn ac2_3_real_socket_correct_pin_sas_matches() {
        let dir_a = TempDir::new().expect("tmpdir_a");
        let dir_b = TempDir::new().expect("tmpdir_b");
        let id_a = BridgeIdentity::load_or_generate(&dir_a.path().to_path_buf()).expect("gen_a");
        let id_b = BridgeIdentity::load_or_generate(&dir_b.path().to_path_buf()).expect("gen_b");
        let pin = "12345678";

        let (invitee_result, dialer_sas) = run_pake_over_pipe(&id_a, &id_b, pin, pin).await;
        let invitee = invitee_result.expect("invitee PAKE must succeed with correct PIN");

        assert_eq!(
            invitee.sas, dialer_sas,
            "BOTH sides must derive the identical SAS with the correct PIN"
        );
        assert_eq!(invitee.sas.len(), 6, "SAS must be 6 chars");
        assert_eq!(
            invitee.peer_spki, id_a.spki_hash,
            "invitee must have dialer's SPKI"
        );
    }

    #[tokio::test]
    async fn ac2_3_real_socket_wrong_pin_sas_differs() {
        let dir_a = TempDir::new().expect("tmpdir_a");
        let dir_b = TempDir::new().expect("tmpdir_b");
        let id_a = BridgeIdentity::load_or_generate(&dir_a.path().to_path_buf()).expect("gen_a");
        let id_b = BridgeIdentity::load_or_generate(&dir_b.path().to_path_buf()).expect("gen_b");

        // Invitee armed with correct PIN; dialer uses wrong PIN.
        let (invitee_result, dialer_sas) =
            run_pake_over_pipe(&id_a, &id_b, "99999999", "12345678").await;
        let invitee =
            invitee_result.expect("PAKE exchange completes even on wrong PIN (SAS diverges)");

        assert_ne!(
            invitee.sas, dialer_sas,
            "wrong PIN → SAS MUST differ on the two sides → human detects mismatch"
        );
    }

    #[tokio::test]
    async fn ac2_3_real_socket_mitm_cert_sas_differs() {
        // MITM scenario: dialer uses a third cert; SAS on invitee is computed with
        // the real dialer SPKI (from PakeInit.our_cert_der) while the dialer uses its own.
        // The invitee's SAS is computed from the MITM cert's SPKI → mismatch detected.
        let dir_a = TempDir::new().expect("tmpdir_a");
        let dir_b = TempDir::new().expect("tmpdir_b");
        let dir_mitm = TempDir::new().expect("tmpdir_mitm");
        let id_a = BridgeIdentity::load_or_generate(&dir_a.path().to_path_buf()).expect("gen_a");
        let id_b = BridgeIdentity::load_or_generate(&dir_b.path().to_path_buf()).expect("gen_b");
        let id_mitm =
            BridgeIdentity::load_or_generate(&dir_mitm.path().to_path_buf()).expect("gen_mitm");
        let pin = "11111111";

        // Dialer uses its real cert; PakeInit.our_cert_der is substituted with MITM cert.
        let (dialer_half, invitee_half) = tokio::io::duplex(65536);
        let (mut dialer_stream, mut invitee_stream) = (dialer_half, invitee_half);

        let id_a_clone = id_a.clone();
        let id_mitm_clone = id_mitm.clone();
        let pin_s = pin.to_string();

        let dialer_task = tokio::spawn(async move {
            let password = Password::new(pin_s.as_bytes());
            let (spake2_state, our_outmsg) = Spake2::<RistrettoGroup>::start_a(
                &password,
                &Spake2Identity::new(b"dialer"),
                &Spake2Identity::new(b"invitee"),
            )
            .expect("start_a");

            // MITM substitutes its cert in PakeInit instead of the dialer's.
            let init = PakeInit {
                wire_v: PAKE_WIRE_VERSION,
                spake2_msg: our_outmsg,
                our_cert_der: id_mitm_clone.cert_der.clone(), // <-- MITM cert
            };
            write_raw_frame(&mut dialer_stream, &serde_json::to_vec(&init).expect("ser"))
                .await
                .expect("write");

            let reply_bytes = read_raw_frame(&mut dialer_stream).await.expect("read");
            let reply: PakeReply = serde_json::from_slice(&reply_bytes).expect("parse");
            let session_key = spake2_state.finish(&reply.spake2_msg).expect("finish");
            // Dialer computes SAS with its REAL cert (id_a), not MITM's.
            let peer_spki =
                compute_spki_hash_from_cert_der(&reply.our_cert_der).expect("peer spki");
            derive_sas(session_key.expose(), &id_a_clone.spki_hash, &peer_spki)
        });

        let active_pin = ActivePin {
            pin: pin.to_string(),
            created_at: Instant::now(),
            attempts: 0,
            used: false,
            spake2_outmsg: None,
            pending_sas: None,
        };
        // Invitee sees MITM cert in PakeInit → computes SAS with MITM SPKI.
        let invitee_result = handle_pairing_connection(
            invitee_stream,
            "127.0.0.1:0".to_string(),
            &id_b,
            Some(active_pin),
        )
        .await;
        let invitee = invitee_result.expect("PAKE completes");
        let dialer_sas = dialer_task.await.expect("dialer");

        // Invitee's peer_spki is MITM's; dialer's peer_spki is invitee's.
        assert_eq!(
            invitee.peer_spki, id_mitm.spki_hash,
            "invitee sees MITM cert"
        );
        // SAS diverges because canonical sort of (invitee, MITM) ≠ sort of (dialer, invitee).
        assert_ne!(
            invitee.sas, dialer_sas,
            "MITM cert → SAS must differ → human detects mismatch"
        );
    }

    #[tokio::test]
    async fn ac2_3_real_socket_no_pin_armed_rejected() {
        let dir_b = TempDir::new().expect("tmpdir_b");
        let id_b = BridgeIdentity::load_or_generate(&dir_b.path().to_path_buf()).expect("gen_b");
        let dir_a = TempDir::new().expect("tmpdir_a");
        let id_a = BridgeIdentity::load_or_generate(&dir_a.path().to_path_buf()).expect("gen_a");

        // No active_pin (None) → invitee must reject immediately.
        let (_dialer_half, invitee_half) = tokio::io::duplex(65536);
        let result = handle_pairing_connection(
            invitee_half,
            "127.0.0.1:0".to_string(),
            &id_b,
            None, // no armed PIN
        )
        .await;

        assert!(
            result.is_err(),
            "invitee must reject connection when no PIN is armed"
        );
        let err = result.unwrap_err();
        assert!(
            err.contains("no active PIN"),
            "expected no-pin error, got: {err}"
        );
    }

    #[tokio::test]
    async fn ac2_3_real_socket_expired_pin_rejected() {
        let dir_b = TempDir::new().expect("tmpdir_b");
        let id_b = BridgeIdentity::load_or_generate(&dir_b.path().to_path_buf()).expect("gen_b");

        let expired_pin = ActivePin {
            pin: "12345678".to_string(),
            created_at: Instant::now() - PIN_TTL - Duration::from_secs(1),
            attempts: 0,
            used: false,
            spake2_outmsg: None,
            pending_sas: None,
        };

        let (_dialer_half, invitee_half) = tokio::io::duplex(65536);
        let result = handle_pairing_connection(
            invitee_half,
            "127.0.0.1:0".to_string(),
            &id_b,
            Some(expired_pin),
        )
        .await;

        assert!(
            result.is_err(),
            "expired PIN must be rejected before PAKE starts"
        );
        let err = result.unwrap_err();
        assert!(err.contains("expired"), "got: {err}");
    }

    #[tokio::test]
    async fn ac2_3_sas_canonical_order_symmetric() {
        // Direct unit test for canonical derive_sas: swapping our/peer MUST yield same SAS.
        let key = [0xABu8; 32];
        let spki_x = "aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111";
        let spki_y = "bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222";

        let sas_xy = derive_sas(&key, spki_x, spki_y);
        let sas_yx = derive_sas(&key, spki_y, spki_x);
        assert_eq!(
            sas_xy, sas_yx,
            "derive_sas must be order-canonical: derive_sas(k, A, B) == derive_sas(k, B, A)"
        );
    }

    // Peer registry round-trip.
    #[test]
    fn ac2_peer_registry_roundtrip() {
        let dir = TempDir::new().expect("tmpdir");
        let dir_path = dir.path().to_path_buf();
        let mut reg = PeerRegistry::load_or_create(&dir_path).expect("create");

        let peer = PinnedPeer {
            schema_v: REGISTRY_SCHEMA_VERSION,
            paired_by: "operator".into(),
            spki_hash: "abc123".to_string(),
            label: "my-laptop".to_string(),
            last_addr: Some("10.0.0.5:9876".to_string()),
            paired_at: 1700000000,
            capability: "research".to_string(),
            pub_key: None,
            vault_sync: false,
        };
        reg.insert(peer.clone()).expect("insert");
        assert!(reg.is_pinned("abc123"));

        let reg2 = PeerRegistry::load_or_create(&dir_path).expect("reload");
        let loaded = reg2
            .get("abc123")
            .expect("peer must be in reloaded registry");
        assert_eq!(loaded.label, "my-laptop");
        assert_eq!(loaded.paired_at, 1700000000);

        // Revoke.
        let mut reg3 = PeerRegistry::load_or_create(&dir_path).expect("reload for revoke");
        reg3.remove("abc123").expect("remove");
        assert!(!reg3.is_pinned("abc123"), "peer must be gone after revoke");
    }

    // -------------------------------------------------------------------------
    // Faz 3: remote data channel — REAL socket round trip (the point of this
    // phase — prove the wire, not just that it compiles).
    // -------------------------------------------------------------------------

    /// End-to-end: A dials B over a REAL TCP+TLS mutually authenticated
    /// connection using the exact production sending path (`remote_send_impl`,
    /// same code `bridge_remote_send` calls) and the exact production
    /// receiving path (`build_server_config` + `ingest_remote_request`, same
    /// code `bridge_remote_listen`'s accept loop calls).
    ///
    /// Asserts: the broker queue receives an `InboundRequest` tagged with the
    /// TLS-VERIFIED sender SPKI (not a self-reported envelope field), the
    /// payload round-trips correctly, and an ack frame comes back to the sender.
    #[tokio::test]
    async fn faz3_real_socket_remote_send_reaches_broker_queue_with_sender_spki() {
        let dir_a = TempDir::new().expect("tmpdir_a");
        let dir_b = TempDir::new().expect("tmpdir_b");
        let id_a = BridgeIdentity::load_or_generate(&dir_a.path().to_path_buf()).expect("gen_a");
        let id_b = BridgeIdentity::load_or_generate(&dir_b.path().to_path_buf()).expect("gen_b");

        // B pins A — so B's PinnedSpkiVerifier accepts A's client cert at handshake.
        let mut reg_b = PeerRegistry::load_or_create(&dir_b.path().to_path_buf()).expect("reg_b");
        reg_b
            .insert(PinnedPeer {
                schema_v: REGISTRY_SCHEMA_VERSION,
                paired_by: "operator".into(),
                spki_hash: id_a.spki_hash.clone(),
                label: "peer-a".to_string(),
                last_addr: None,
                paired_at: unix_now(),
                capability: "research".to_string(),
                pub_key: None,
                vault_sync: false,
            })
            .expect("pin a in b");
        let reg_b_arc = Arc::new(Mutex::new(reg_b));

        // Real TCP listener on an ephemeral loopback port.
        let tcp_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = tcp_listener.local_addr().expect("local_addr");

        let server_config = build_server_config(&id_b, reg_b_arc.clone())
            .await
            .expect("server config");
        let acceptor = TlsAcceptor::from(Arc::new(server_config));

        // The SAME broker queue shape BridgeState uses.
        let (tx, mut rx) = mpsc::channel::<InboundRequest>(16);
        let staged: Arc<tokio::sync::Mutex<HashMap<String, InboundRequest>>> =
            Arc::new(tokio::sync::Mutex::new(HashMap::new()));

        // Receiving side: accept ONE connection, run the exact production ingest logic.
        let staged_clone = staged.clone();
        let accept_task = tokio::spawn(async move {
            let (stream, _peer_addr) = tcp_listener.accept().await.expect("tcp accept");
            let mut tls_stream = acceptor
                .accept(stream)
                .await
                .expect("tls accept must succeed (A is pinned in B's registry)");

            // Extract the verified client SPKI exactly like bridge_remote_listen does.
            let peer_spki = {
                let (_io, conn) = tls_stream.get_ref();
                conn.peer_certificates()
                    .and_then(|certs| certs.first())
                    .and_then(|cert| compute_spki_hash_from_cert_der(cert.as_ref()).ok())
                    .expect("client cert must be present and verifiable post-handshake")
            };

            let body = read_raw_frame(&mut tls_stream)
                .await
                .expect("read request frame");
            let env: Envelope = serde_json::from_slice(&body).expect("parse envelope");
            assert_eq!(env.envelope_type, EnvelopeType::Request);

            let ack = ingest_remote_request(env, &peer_spki, &tx, &staged_clone).await;
            let ack_bytes = serde_json::to_vec(&ack).expect("serialize ack");
            write_raw_frame(&mut tls_stream, &ack_bytes)
                .await
                .expect("write ack");
            peer_spki
        });

        // Sending side: A pins B — so PinnedServerCertVerifier trusts B's server cert.
        let mut reg_a = PeerRegistry::load_or_create(&dir_a.path().to_path_buf()).expect("reg_a");
        reg_a
            .insert(PinnedPeer {
                schema_v: REGISTRY_SCHEMA_VERSION,
                paired_by: "operator".into(),
                spki_hash: id_b.spki_hash.clone(),
                label: "peer-b".to_string(),
                last_addr: Some(addr.to_string()),
                paired_at: unix_now(),
                capability: "research".to_string(),
                pub_key: None,
                vault_sync: false,
            })
            .expect("pin b in a");

        let state_a = RemoteBridgeState::default();
        *state_a.identity.lock().await = Some(Arc::new(id_a.clone()));
        *state_a.registry.lock().await = Some(Arc::new(Mutex::new(reg_a)));

        let req_id = remote_send_impl(
            id_b.spki_hash.clone(),
            "question".to_string(),
            serde_json::json!({ "text": "hello from A" }),
            &state_a,
        )
        .await
        .expect("remote_send_impl must succeed with correct mutual pinning");

        // The dialer learned the acceptor's key from the certificate it just verified.
        let learned = state_a.registry.lock().await.as_ref().unwrap().lock().await.get(&id_b.spki_hash).unwrap().pub_key.clone();
        assert_eq!(learned, ed25519_key_from_cert(&id_b.cert_der).map(|k| hex_encode(&k)));

        let observed_peer_spki = accept_task.await.expect("accept task");
        assert_eq!(
            observed_peer_spki, id_a.spki_hash,
            "receiver must see A's verified TLS client SPKI"
        );

        // Broker queue assertion — the SENDER's SPKI, not a self-reported field.
        let queued = rx
            .try_recv()
            .expect("broker queue must have received the request");
        assert_eq!(queued.req_id, req_id);
        assert_eq!(
            queued.peer, id_a.spki_hash,
            "InboundRequest.peer must be the TLS-verified sender identity"
        );
        assert_eq!(queued.payload["text"], "hello from A");
        assert_eq!(
            queued.approval,
            BridgeApprovalState::NotRequired,
            "a question (not a shell task) requires no approval"
        );
    }

    /// Fail-closed: sending to an unpinned/unknown peer must error, and must
    /// NEVER fall back to any unauthenticated path.
    #[tokio::test]
    async fn faz3_send_to_unpinned_peer_fails_closed() {
        let dir_a = TempDir::new().expect("tmpdir_a");
        let id_a = BridgeIdentity::load_or_generate(&dir_a.path().to_path_buf()).expect("gen_a");
        let state_a = RemoteBridgeState::default();
        *state_a.identity.lock().await = Some(Arc::new(id_a));
        *state_a.registry.lock().await = Some(Arc::new(Mutex::new(
            PeerRegistry::load_or_create(&dir_a.path().to_path_buf()).expect("reg_a"),
        )));

        let err = remote_send_impl(
            "deadbeef-not-a-real-pinned-peer".to_string(),
            "question".to_string(),
            serde_json::json!({}),
            &state_a,
        )
        .await
        .expect_err("must fail closed for unknown/unpaired peer");
        assert!(
            err.contains("not paired"),
            "expected a clear not-paired error, got: {err}"
        );
    }

    /// Direct unit test of the mutual-auth verifier: a server cert whose SPKI
    /// does not match the pinned peer MUST be rejected; the correct SPKI MUST
    /// be accepted. This is the core assertion behind "fail-closed" dialing.
    #[test]
    fn faz3_pinned_server_cert_verifier_rejects_mismatched_spki() {
        use rustls::client::danger::ServerCertVerifier;

        let dir_b = TempDir::new().expect("tmpdir_b");
        let dir_c = TempDir::new().expect("tmpdir_c");
        let id_b = BridgeIdentity::load_or_generate(&dir_b.path().to_path_buf()).expect("gen_b");
        let id_c = BridgeIdentity::load_or_generate(&dir_c.path().to_path_buf()).expect("gen_c");

        let end_entity = CertificateDer::from(id_b.cert_der.clone());
        let server_name = rustls::pki_types::ServerName::try_from("muya-bridge").unwrap();
        let now = rustls::pki_types::UnixTime::now();

        // Wrong expected SPKI (id_c) presented with B's actual cert → reject.
        let verifier_wrong = PinnedServerCertVerifier {
            expected_spki: id_c.spki_hash.clone(),
        };
        let result_wrong =
            verifier_wrong.verify_server_cert(&end_entity, &[], &server_name, &[], now);
        assert!(
            result_wrong.is_err(),
            "must reject a server cert whose SPKI != the expected pinned SPKI"
        );

        // Correct expected SPKI (id_b) → accept.
        let verifier_ok = PinnedServerCertVerifier {
            expected_spki: id_b.spki_hash.clone(),
        };
        let result_ok = verifier_ok.verify_server_cert(&end_entity, &[], &server_name, &[], now);
        assert!(
            result_ok.is_ok(),
            "must accept the correctly pinned server cert SPKI"
        );
    }

    /// Real-socket fail-closed test: A's registry has a stale/incorrect pin
    /// (SPKI of a third identity, `id_c`) whose `last_addr` actually points at
    /// B's real listener. This simulates a stale registry entry OR an active
    /// network-level redirect (MITM). The dialer MUST reject the connection —
    /// it must NEVER silently accept B's cert just because it reached the
    /// expected network address.
    #[tokio::test]
    async fn faz3_server_cert_spki_mismatch_rejected_at_handshake_real_socket() {
        let dir_a = TempDir::new().expect("tmpdir_a");
        let dir_b = TempDir::new().expect("tmpdir_b");
        let dir_c = TempDir::new().expect("tmpdir_c");
        let id_a = BridgeIdentity::load_or_generate(&dir_a.path().to_path_buf()).expect("gen_a");
        let id_b = BridgeIdentity::load_or_generate(&dir_b.path().to_path_buf()).expect("gen_b");
        let id_c = BridgeIdentity::load_or_generate(&dir_c.path().to_path_buf()).expect("gen_c");

        // B pins A — the handshake would otherwise succeed on B's side.
        let mut reg_b = PeerRegistry::load_or_create(&dir_b.path().to_path_buf()).expect("reg_b");
        reg_b
            .insert(PinnedPeer {
                schema_v: REGISTRY_SCHEMA_VERSION,
                paired_by: "operator".into(),
                spki_hash: id_a.spki_hash.clone(),
                label: "peer-a".to_string(),
                last_addr: None,
                paired_at: unix_now(),
                capability: "research".to_string(),
                pub_key: None,
                vault_sync: false,
            })
            .expect("pin a in b");
        let reg_b_arc = Arc::new(Mutex::new(reg_b));

        let tcp_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = tcp_listener.local_addr().expect("addr");
        let server_config = build_server_config(&id_b, reg_b_arc)
            .await
            .expect("server config");
        let acceptor = TlsAcceptor::from(Arc::new(server_config));

        let accept_task = tokio::spawn(async move {
            let (stream, _addr) = tcp_listener.accept().await.expect("tcp accept");
            // The TLS handshake must fail (client aborts before completing) because
            // the client expects id_c's SPKI but B presents id_b's cert.
            acceptor.accept(stream).await
        });

        // A "pins" id_c's SPKI but the address actually routes to B's real listener.
        let mut reg_a = PeerRegistry::load_or_create(&dir_a.path().to_path_buf()).expect("reg_a");
        reg_a
            .insert(PinnedPeer {
                schema_v: REGISTRY_SCHEMA_VERSION,
                paired_by: "operator".into(),
                spki_hash: id_c.spki_hash.clone(),
                label: "peer-mislabeled".to_string(),
                last_addr: Some(addr.to_string()),
                paired_at: unix_now(),
                capability: "research".to_string(),
                pub_key: None,
                vault_sync: false,
            })
            .expect("pin c in a");

        let state_a = RemoteBridgeState::default();
        *state_a.identity.lock().await = Some(Arc::new(id_a));
        *state_a.registry.lock().await = Some(Arc::new(Mutex::new(reg_a)));

        let result = remote_send_impl(
            id_c.spki_hash.clone(),
            "question".to_string(),
            serde_json::json!({}),
            &state_a,
        )
        .await;

        assert!(
            result.is_err(),
            "dialer must reject a server-cert SPKI that doesn't match the pinned peer"
        );
        let err = result.unwrap_err();
        assert!(
            err.contains("TLS connect") || err.to_lowercase().contains("spki"),
            "expected a TLS/SPKI rejection error, got: {err}"
        );

        // Server-side: the handshake attempt must not silently succeed either —
        // it errors, or the client aborts before completion (timeout is also
        // an acceptable outcome of a rejected handshake).
        let server_outcome =
            tokio::time::timeout(std::time::Duration::from_secs(2), accept_task).await;
        if let Ok(join_result) = server_outcome {
            let tls_result = join_result.expect("join");
            assert!(
                tls_result.is_err(),
                "server-side TLS accept must also fail/abort when the client rejects the handshake"
            );
        }
    }

    // -------------------------------------------------------------------------
    // Vault-sync group membership (P2 Task 1)
    // -------------------------------------------------------------------------

    fn state_with(dir: &std::path::Path, id: &BridgeIdentity) -> RemoteBridgeState {
        let state = RemoteBridgeState::default();
        *state.identity.try_lock().unwrap() = Some(Arc::new(id.clone()));
        let reg = PeerRegistry::load_or_create(&dir.to_path_buf()).expect("registry");
        *state.registry.try_lock().unwrap() = Some(Arc::new(Mutex::new(reg)));
        state
    }

    async fn pin(state: &RemoteBridgeState, id: &BridgeIdentity, label: &str, key: Option<[u8; 32]>) {
        let (_i, reg) = state.ensure_initialized().await.unwrap();
        reg.lock()
            .await
            .insert(PinnedPeer {
                schema_v: REGISTRY_SCHEMA_VERSION,
                spki_hash: id.spki_hash.clone(),
                label: label.into(),
                last_addr: None,
                paired_at: 0,
                capability: "research".into(),
                paired_by: "operator".into(),
                pub_key: key.map(|k| hex_encode(&k)),
                vault_sync: false,
            })
            .unwrap();
    }

    fn fresh_identity() -> (TempDir, BridgeIdentity) {
        let d = TempDir::new().unwrap();
        let id = BridgeIdentity::load_or_generate(&d.path().to_path_buf()).unwrap();
        (d, id)
    }

    #[test]
    fn old_registry_json_loads_with_defaults() {
        let dir = TempDir::new().unwrap();
        let old = r#"{"abc":{"schema_v":1,"spki_hash":"abc","label":"old","last_addr":null,"paired_at":1,"capability":"research"}}"#;
        fs::write(dir.path().join("peer_registry.json"), old).unwrap();
        let reg = PeerRegistry::load_or_create(&dir.path().to_path_buf()).expect("old registry must load");
        let p = reg.get("abc").unwrap();
        assert_eq!(p.pub_key, None);
        assert!(!p.vault_sync);
        assert_eq!(p.paired_by, "operator");
    }

    #[test]
    fn key_from_cert_matches_spki_hash() {
        let (_d, id) = fresh_identity();
        let key = ed25519_key_from_cert(&id.cert_der).expect("ed25519 cert");
        assert!(key_matches_spki_hash(&key, &id.spki_hash));
    }

    #[test]
    fn wrong_key_does_not_match() {
        let (_d, a) = fresh_identity();
        let (_d2, b) = fresh_identity();
        let key_b = ed25519_key_from_cert(&b.cert_der).unwrap();
        assert!(!key_matches_spki_hash(&key_b, &a.spki_hash));
        assert!(!key_matches_spki_hash(&[0u8; 32], &a.spki_hash));
        assert!(ed25519_key_from_cert(b"not a certificate").is_none());
    }

    #[tokio::test]
    async fn pairing_stores_pub_key() {
        let (_da, id_a) = fresh_identity();
        let (db, id_b) = fresh_identity();
        let (invitee_result, _sas) = run_pake_over_pipe(&id_a, &id_b, "12345678", "12345678").await;
        let invitee = invitee_result.expect("pairing");
        let key_a = ed25519_key_from_cert(&id_a.cert_der).unwrap();
        assert_eq!(invitee.peer_key, Some(key_a));

        // Confirm on the invitee side, as the listener task does, and read the registry back from disk.
        let state_b = state_with(db.path(), &id_b);
        *state_b.active_pin.lock().await = Some(ActivePin {
            pin: String::new(),
            created_at: Instant::now(),
            attempts: 0,
            used: true,
            spake2_outmsg: None,
            pending_sas: Some(PendingSas {
                sas: invitee.sas.clone(),
                peer_spki: invitee.peer_spki.clone(),
                peer_label: invitee.peer_label.clone(),
                peer_addr: invitee.peer_addr.clone(),
                we_dialed: false,
                peer_key: invitee.peer_key,
            }),
        });
        let (peer, _) = pair_confirm_impl(&state_b, true, Some(&invitee.sas), Some("a".into())).await.unwrap();
        assert_eq!(peer.pub_key.as_deref(), Some(hex_encode(&key_a).as_str()));
        assert!(!peer.vault_sync, "pairing never switches sync on");
        let reloaded = PeerRegistry::load_or_create(&db.path().to_path_buf()).unwrap();
        assert_eq!(reloaded.get(&id_a.spki_hash).unwrap().pub_key, peer.pub_key);
    }

    #[tokio::test]
    async fn set_vault_sync_requires_pub_key() {
        let (d, me) = fresh_identity();
        let (_dp, peer) = fresh_identity();
        let state = state_with(d.path(), &me);
        pin(&state, &peer, "p", None).await;
        let err = set_peer_vault_sync(&state, &peer.spki_hash, true).await.unwrap_err();
        assert!(err.contains("connect once over the bridge, or pair again"), "{err}");
        assert!(sync_members(&state).await.is_empty());
        assert!(set_peer_vault_sync(&state, &peer.spki_hash, false).await.is_ok(), "switching off needs no key");
        assert!(set_peer_vault_sync(&state, "unknown", true).await.is_err());
        pin(&state, &peer, "p", ed25519_key_from_cert(&peer.cert_der)).await;
        set_peer_vault_sync(&state, &peer.spki_hash, true).await.unwrap();
        assert_eq!(sync_members(&state).await.len(), 1);
    }

    #[tokio::test]
    async fn sync_members_lists_only_switched_on_peers() {
        let (d, me) = fresh_identity();
        let (_d1, on) = fresh_identity();
        let (_d2, off) = fresh_identity();
        let (_d3, forged) = fresh_identity();
        let (_d4, other) = fresh_identity();
        let state = state_with(d.path(), &me);
        pin(&state, &on, "on", ed25519_key_from_cert(&on.cert_der)).await;
        pin(&state, &off, "off", ed25519_key_from_cert(&off.cert_der)).await;
        // A registry edited by hand: a key that is not the pinned one must never become a member.
        pin(&state, &forged, "forged", ed25519_key_from_cert(&other.cert_der)).await;
        set_peer_vault_sync(&state, &on.spki_hash, true).await.unwrap();
        set_peer_vault_sync(&state, &forged.spki_hash, true).await.unwrap();
        let members = sync_members(&state).await;
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].spki_hash, on.spki_hash);
        assert_eq!(members[0].label, "on");
        assert_eq!(Some(members[0].pub_key), ed25519_key_from_cert(&on.cert_der));
    }

    #[tokio::test]
    async fn revoke_removes_member() {
        let (d, me) = fresh_identity();
        let (_dp, peer) = fresh_identity();
        let state = state_with(d.path(), &me);
        pin(&state, &peer, "p", ed25519_key_from_cert(&peer.cert_der)).await;
        set_peer_vault_sync(&state, &peer.spki_hash, true).await.unwrap();
        assert_eq!(sync_members(&state).await.len(), 1);
        revoke_impl(&state, &peer.spki_hash).await.unwrap();
        assert!(sync_members(&state).await.is_empty());
    }

    #[tokio::test]
    async fn data_connection_fills_a_missing_pub_key() {
        let (d, me) = fresh_identity();
        let (_dp, peer) = fresh_identity();
        let (_dx, stranger) = fresh_identity();
        let state = state_with(d.path(), &me);
        pin(&state, &peer, "p", None).await;
        let (_i, reg) = state.ensure_initialized().await.unwrap();
        remember_peer_key(&reg, &stranger.spki_hash, &stranger.cert_der).await;
        remember_peer_key(&reg, &peer.spki_hash, &stranger.cert_der).await;
        assert_eq!(reg.lock().await.get(&peer.spki_hash).unwrap().pub_key, None, "a certificate of another identity must not be stored");
        remember_peer_key(&reg, &peer.spki_hash, &peer.cert_der).await;
        let key = ed25519_key_from_cert(&peer.cert_der).unwrap();
        assert_eq!(reg.lock().await.get(&peer.spki_hash).unwrap().pub_key, Some(hex_encode(&key)));
    }

    #[test]
    fn identity_seed_roundtrip() {
        let (_d, id) = fresh_identity();
        let seed = identity_seed(&id).expect("seed");
        // A v1 PKCS#8 built from the seed alone must yield the key the certificate carries.
        let mut v1 = vec![0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];
        v1.extend_from_slice(&seed);
        let pair = KeyPair::try_from(v1.as_slice()).expect("seed-only pkcs8 loads");
        assert_eq!(pair.public_key_raw(), &ed25519_key_from_cert(&id.cert_der).unwrap());
        let mut bad = id.clone();
        bad.key_der = vec![0u8; 48];
        assert!(identity_seed(&bad).is_err());
    }

    #[derive(Clone)]
    struct NoopHost(Arc<RemoteBridgeState>);

    impl BridgeHost for NoopHost {
        fn emit<P: serde::Serialize + Clone>(&self, _event: &str, _payload: P) -> Result<(), String> {
            Ok(())
        }
        fn runtime(&self) -> tokio::runtime::Handle {
            tokio::runtime::Handle::current()
        }
        fn remote_state(&self) -> &RemoteBridgeState {
            &self.0
        }
        fn running_sessions(&self) -> Result<Vec<crate::broker::AgentSession>, String> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn listener_fills_a_missing_pub_key() {
        let (da, id_a) = fresh_identity();
        let (db, id_b) = fresh_identity();
        let host = NoopHost(Arc::new(state_with(db.path(), &id_b)));
        pin(&host.0, &id_a, "a", None).await;
        remote_listen_impl(&host.0, true, "127.0.0.1:0", &host).await.expect("listen");
        let addr = host.0.listener.lock().await.as_ref().unwrap().local_addr().unwrap();

        let state_a = state_with(da.path(), &id_a);
        pin(&state_a, &id_b, "b", None).await;
        let (_i, reg_a) = state_a.ensure_initialized().await.unwrap();
        let mut b = reg_a.lock().await.get(&id_b.spki_hash).unwrap().clone();
        b.last_addr = Some(addr.to_string());
        reg_a.lock().await.insert(b).unwrap();
        remote_send_impl(id_b.spki_hash.clone(), "question".into(), serde_json::json!({}), &state_a).await.expect("send");

        let key_a = ed25519_key_from_cert(&id_a.cert_der).map(|k| hex_encode(&k));
        let (_i, reg_b) = host.0.ensure_initialized().await.unwrap();
        let mut learned = None;
        for _ in 0..100 {
            learned = reg_b.lock().await.get(&id_a.spki_hash).unwrap().pub_key.clone();
            if learned.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        remote_listen_impl(&host.0, false, "", &host).await.unwrap();
        assert_eq!(learned, key_a);
        }

    // A certificate recorded before the DER parser was hardened, with the hash the old parser gave for it.
    const FIXED_CERT_HEX: &str = "3081e0308193a003020102021424e25f3d261b1ade3b458c73c85b3b669ff299aa300506032b657030003020170d3234303130313030303030305a180f32313234303130313030303030305a3000302a300506032b657003210039fc6c9a3ce4fbc8dd0bf2c1c0da795c81c0ce61e8cebc8ef50502a9e214f92ea31d301b30190603551d110101ff040f300d820b6d7579612d627269646765300506032b6570034100a83b09359a139119c60d6e5a1288e56de627f595efd2fa9fc422266d5f6aba906c258889640dd7c1374da0a52d836eae9673ffb2c1285210f20a745ce0c0450c";
    const FIXED_CERT_SPKI_HASH: &str = "aa36066ef11f0ca9f86b33994444a61b3f25bc1a31559b09f1666d6b8f4e4804";

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn valid_cert_hash_unchanged() {
        let der = unhex(FIXED_CERT_HEX);
        assert_eq!(compute_spki_hash_from_cert_der(&der).unwrap(), FIXED_CERT_SPKI_HASH);
        let key = ed25519_key_from_cert(&der).expect("ed25519");
        assert!(key_matches_spki_hash(&key, FIXED_CERT_SPKI_HASH));
    }

    #[test]
    fn malformed_cert_never_panics() {
        let probe = |der: &[u8]| {
            // Only "does not panic" matters for most inputs; a result is fine either way.
            let _ = compute_spki_hash_from_cert_der(der);
            let _ = ed25519_key_from_cert(der);
        };
        let mut huge_len = vec![0x30, 0x88];
        huge_len.extend_from_slice(&[0xFF; 8]);
        huge_len.extend_from_slice(&[0u8; 16]);
        for bad in [huge_len.clone(), vec![], vec![0x30], vec![0x30, 0x80], vec![0x30, 0x84, 0xFF, 0xFF, 0xFF, 0xFF], vec![0x30, 0x05, 0x30]] {
            assert!(compute_spki_hash_from_cert_der(&bad).is_err(), "{bad:02x?}");
            assert!(ed25519_key_from_cert(&bad).is_none(), "{bad:02x?}");
        }
        // An inner element that claims more bytes than the certificate has left.
        let good = unhex(FIXED_CERT_HEX);
        let mut inner = good.clone();
        let sig_alg = good.windows(7).position(|w| w == [0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70]).unwrap();
        inner[sig_alg + 1] = 0x7f;
        assert!(compute_spki_hash_from_cert_der(&inner).is_err());
        // Every truncation, and every length-looking byte replaced by an extreme value.
        for n in 0..good.len() {
            probe(&good[..n]);
        }
        for i in 0..good.len() {
            for v in [0x00u8, 0x01, 0x7f, 0x80, 0x81, 0x82, 0x84, 0x88, 0xff] {
                let mut m = good.clone();
                m[i] = v;
                probe(&m);
            }
        }
        // Deterministic pseudo-random bytes, behind sequence-looking headers, up to 1 MB.
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        };
        for size in [1usize, 2, 3, 9, 64, 1000, 65_536, 1 << 20] {
            for head in [&[][..], &[0x30][..], &[0x30, 0x82][..], &[0x30, 0x84][..], &[0x30, 0x88][..]] {
                let mut buf: Vec<u8> = head.to_vec();
                buf.extend((0..size).map(|_| next()));
                probe(&buf);
            }
        }
    }

    #[tokio::test]
    async fn panicking_pairing_handlers_do_not_pin_the_window_open() {
        // 25 dialers from different addresses whose handler panics, then nobody. Each panic must count as a
        // failed attempt (so the window closes at 20) instead of leaking an in-flight slot forever.
        let mut n = 0u8;
        let accept = move || {
            n += 1;
            let k = n;
            async move {
                if k <= 25 {
                    Ok(((), SocketAddr::from(([10, 0, 0, k], 4000))))
                } else {
                    std::future::pending().await
                }
            }
        };
        let handle = |_s: (), _a: SocketAddr| async move {
            if true {
                panic!("hostile input reached a bug");
            }
            Err::<PairingResult, String>("unreachable".into())
        };
        let out = tokio::time::timeout(Duration::from_secs(5), pairing_accept_loop(accept, handle, |_, _| {}))
            .await
            .expect("the window stayed open: panics were not counted");
        assert!(out.is_none());
    }

    #[tokio::test]
    async fn repairing_same_peer_keeps_vault_sync() {
        let (d, me) = fresh_identity();
        let (_dp, peer) = fresh_identity();
        let state = state_with(d.path(), &me);
        let key = ed25519_key_from_cert(&peer.cert_der);
        pin(&state, &peer, "p", key).await;
        set_peer_vault_sync(&state, &peer.spki_hash, true).await.unwrap();
        *state.active_pin.lock().await = Some(ActivePin {
            pin: String::new(),
            created_at: Instant::now(),
            attempts: 0,
            used: true,
            spake2_outmsg: None,
            pending_sas: Some(PendingSas {
                sas: "ABC123".into(),
                peer_spki: peer.spki_hash.clone(),
                peer_label: "p again".into(),
                peer_addr: "127.0.0.1:1".into(),
                we_dialed: false,
                peer_key: key,
            }),
        });
        let (re, _) = pair_confirm_impl(&state, true, Some("ABC123"), None).await.unwrap();
        assert!(re.vault_sync, "pairing the same device again must not drop it from the group");
        assert_eq!(sync_members(&state).await.len(), 1);
    }

    #[tokio::test]
    async fn failed_save_rolls_back_vault_sync() {
        let (d, me) = fresh_identity();
        let (_dp, peer) = fresh_identity();
        let state = state_with(d.path(), &me);
        pin(&state, &peer, "p", ed25519_key_from_cert(&peer.cert_der)).await;
        // A registry file that cannot be written: the save fails after the in-memory change.
        let file = d.path().join("peer_registry.json");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o400)).unwrap();
        let err = set_peer_vault_sync(&state, &peer.spki_hash, true).await.unwrap_err();
        assert!(err.contains("write"), "{err}");
        let (_i, reg) = state.ensure_initialized().await.unwrap();
        assert!(!reg.lock().await.get(&peer.spki_hash).unwrap().vault_sync, "memory must match what is on disk");
        assert!(sync_members(&state).await.is_empty());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        set_peer_vault_sync(&state, &peer.spki_hash, true).await.unwrap();
        assert_eq!(sync_members(&state).await.len(), 1);
    }
}

//! Protocol v1 between Muya.app, `muyad` and `muya-ptyd` (PRD §5, AC5).
//!
//! A stream is a sequence of frames: `u32` big-endian length, then the frame body. The body's
//! first byte is its kind:
//! - [`KIND_CONTROL`]: a UTF-8 JSON [`Control`] message (requests, replies, events);
//! - [`KIND_OUTPUT`]: terminal output, `session u64 | seq u64 | bytes` (big-endian);
//! - [`KIND_INPUT`]: terminal input, `session u64 | bytes`.
//!
//! Terminal bytes travel raw; only control messages are JSON. Bodies are capped at
//! [`MAX_FRAME`]; senders split larger payloads into [`CHUNK`]-sized frames.
//!
//! Every connection starts with [`Control::Hello`] from the client and [`Control::Welcome`] or a
//! typed [`Control::Error`] from the server ([`negotiate`]): the major version must match, any
//! minor version from [`MINOR_FLOOR`] up is accepted (N-1 clients keep working).
//!
//! Version skew (PRD R7, AC19): when the majors differ the server's `Incompatible` error carries an
//! [`Incompat`] (running versions, the version it requires, the version a client can speak to keep
//! working, and the live sessions with their Claude session ids). The app then offers "restart
//! sessions now / later". *Later*: it reconnects with `Hello{major,minor} = Incompat::speak` and sends
//! only messages whose [`min_minor`] the server's minor covers (the daemon enforces that per
//! connection: a message above the announced minor gets `BadRequest`). *Now*: [`Control::Upgrade`].

use serde::{Deserialize, Serialize};

pub const PROTO_MAJOR: u16 = 1;
pub const PROTO_MINOR: u16 = 6;
/// Oldest minor of the same major a server still serves. A hello below it is `Incompatible`.
pub const MINOR_FLOOR: u16 = 0;
/// First minor that understands [`Control::Detach`].
pub const MINOR_DETACH: u16 = 1;
/// First minor that understands [`Control::Rpc`] / [`Control::RpcReply`] / [`Control::RpcCancel`].
pub const MINOR_RPC: u16 = 2;
/// First minor that understands [`Control::Upgrade`] / [`Control::Upgrading`] and `SessionInfo::cwd`.
pub const MINOR_UPGRADE: u16 = 3;
/// Handoff, Park, Unpark and the uuid fields (PRD update-keeps-sessions §2.1).
pub const MINOR_HANDOFF: u16 = 4;
/// `FolderProbe` / `FolderProbeResult` (PRD folder-access): the daemon asks macOS for one protected folder.
pub const MINOR_FOLDER_ACCESS: u16 = 5;
/// First minor that understands [`Control::Resized`].
pub const MINOR_RESIZED: u16 = 6;
/// The folder names a `FolderProbe` may carry; the daemons derive the paths themselves (D8).
pub const PROBE_FOLDERS: [&str; 3] = ["documents", "desktop", "downloads"];
/// The statuses a `FolderProbeResult` may carry.
pub const PROBE_STATUSES: [&str; 6] = ["granted", "denied", "missing", "error", "skipped", "interrupted"];
/// Bound of one parked VT snapshot (D14): muyad's 5.5 MB scrollback plus encoding overhead; larger -> `TooLarge`.
pub const PARK_MAX_BYTES: usize = 8 << 20;

pub const MOD_SHIFT: u16 = 1;
pub const MOD_ALT: u16 = 2;
pub const MOD_CTRL: u16 = 4;
pub const MOD_SUPER: u16 = 8;

pub const KIND_CONTROL: u8 = 1;
pub const KIND_OUTPUT: u8 = 2;
pub const KIND_INPUT: u8 = 3;

/// Largest frame body accepted; a peer sending more is broken or hostile and is disconnected.
pub const MAX_FRAME: usize = 16 << 20;
/// Payloads above this are split (PRD §5: large payloads are chunked).
pub const CHUNK: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    App,
    Muyad,
    Muyactl,
    Sidecar,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// Major protocol version differs; the client must be updated or the daemon restarted.
    Incompatible,
    /// Peer failed the code-signing or session check.
    Refused,
    /// The request was not understood or is not allowed for this role.
    BadRequest,
    NoSuchSession,
    /// ptyd/muyad not approved in Login Items (PRD AC21).
    NotApproved,
    Internal,
    /// (minor >= 4) A payload above its bound (a parked snapshot over `PARK_MAX_BYTES`).
    TooLarge,
    /// (minor >= 4) Input held during a ptyd handoff is above `HELD_INPUT_MAX` for that session: the frame was not
    /// taken (never cut). Sent only to a peer that announced minor >= 4; older ones get `Internal`.
    Busy,
}

/// Why ptyd refused a [`Control::Handoff`]. Every refusal leaves every session untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffRefusal {
    /// The target file is not signed by this build's team with the ptyd identifier.
    NotSigned,
    /// The target's cdhash differs from the one muyad pinned, or the verify child reported another.
    CdhashMismatch,
    /// The target reads no schema this writer can write.
    SchemaMismatch,
    /// `--handoff-probe` failed, answered garbage or did not answer within 2 s.
    ProbeFailed,
    /// `--handoff-verify` refused the blob or did not answer within 5 s.
    VerifyFailed,
    /// The in-place exec failed after its retries (sent after `HandoffStarting`).
    ExecFailed,
    /// Another handoff or upgrade is under way, or the process is not in a state to hand off.
    Busy,
}

/// Information about one PTY session owned by ptyd.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: u64,
    pub pid: i32,
    pub cols: u16,
    pub rows: u16,
    /// Sequence number one past the last output byte.
    pub end_seq: u64,
    pub exited: Option<i32>,
    /// (minor >= 3) The folder the session was started in; empty when the daemon does not know.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    /// (minor >= 4) The session's stable id, minted by muyad (see [`is_uuid`]); `None` from an older ptyd.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
}

/// A protocol version as a daemon or client reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub major: u16,
    pub minor: u16,
    pub build: String,
}

/// One live session as the "restart now / later" dialog and the resume plan describe it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveSession {
    pub id: u64,
    pub pid: i32,
    /// Where the session was started; `claude --resume <id>` must run here.
    pub cwd: String,
    /// The Claude conversation running in it, when there is one (`claude --resume <id>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exited: Option<i32>,
}

/// Why a hello was refused for its version, and what to do about it (AC19).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Incompat {
    /// What the server runs.
    pub daemon: Version,
    /// What the client announced.
    pub client: Version,
    /// The oldest client the server serves: its major, [`MINOR_FLOOR`].
    pub required: Version,
    /// The hello a client can send to keep using the running server ("later"): the server's own
    /// major and minor. Messages beyond what both sides know stay unused (see [`min_minor`]).
    pub speak: Version,
    /// The sessions a restart would end.
    pub sessions: Vec<LiveSession>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Control {
    Hello { major: u16, minor: u16, role: Role, build: String },
    Welcome { major: u16, minor: u16, server_build: String },
    /// `detail` is set on [`ErrorCode::Incompatible`] from a server that knows about version skew.
    Error {
        code: ErrorCode,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<Box<Incompat>>,
    },

    // Requests to ptyd (from muyad).
    /// `uuid` (minor >= 4) is optional so a 1.3 peer, which ignores unknown fields, keeps working.
    Spawn {
        argv: Vec<String>,
        cwd: String,
        env: Vec<(String, String)>,
        cols: u16,
        rows: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uuid: Option<String>,
    },
    Spawned { id: u64, pid: i32 },
    List,
    Sessions { sessions: Vec<SessionInfo> },
    /// Attach to output: ptyd replies [`Control::Attached`], then sends the ring from `start_seq`
    /// as output frames, then live output.
    Attach { id: u64 },
    Attached { id: u64, start_seq: u64, end_seq: u64, modes: String },
    /// (minor >= 1, muyad) Stops this connection's output stream for a session but keeps
    /// [`Control::Screen`] and [`Control::Exited`] flowing; works without a prior `Attach`. A later
    /// `Attach` resumes with a fresh snapshot. Lets the app keep a VT replica only for visible sessions.
    Detach { id: u64 },
    Resize { id: u64, cols: u16, rows: u16 },
    /// (minor >= 6, muyad -> app) The output after this message is for this size, the output before it for the size before.
    /// Sent to a connection that streams the session, and before each snapshot.
    Resized { id: u64, cols: u16, rows: u16 },
    /// Repaint request after a lossy re-adopt: ptyd jiggles the size (SIGWINCH).
    Resync { id: u64 },
    Signal { id: u64, signal: i32 },
    /// Ends a session: SIGHUP to its process group if still running, ring wiped, entry removed.
    Close { id: u64 },

    // Input the app hands to muyad, which encodes it for the session's current modes (muyad holds
    // the authoritative terminal state; PRD "typing in muyad").
    /// `key`: a key name (`enter`, `tab`, `backspace`, `escape`, `up`, `down`, `left`, `right`,
    /// `home`, `end`, `page_up`, `page_down`, `delete`, `insert`, `f1`..`f12`, `space`, or a single
    /// character); `mods` bits: [`MOD_SHIFT`], [`MOD_ALT`], [`MOD_CTRL`], [`MOD_SUPER`].
    Key { id: u64, key: String, mods: u16, text: Option<String> },
    /// Pasted text: control bytes neutralised, bracketed when the program asked for it.
    Paste { id: u64, text: String },
    /// Mouse event at a cell (0-based). `button`: left|middle|right|wheel_up|wheel_down|none;
    /// `action`: press|release|motion.
    Mouse { id: u64, col: u16, row: u16, button: String, action: String, mods: u16 },
    /// Debug builds only (PRD AC6: no dump in release): a session's modes and screen fingerprint.
    Inspect { id: u64 },
    Inspected { modes: String, fingerprint: String, screen: String },
    Ok,

    // Events.
    Exited { id: u64, status: i32 },
    /// What the user sees on a Claude screen (mode, activity, permission dialog, busy), as the JSON
    /// of `muya_core::screen::ScreenState`; sent when it changes.
    Screen { id: u64, state: String },
    /// An app-level event the daemon-hosted MCP broker wants the UI to see (`ssh-broker-open`,
    /// `muya://deliver-message`, ...). `payload` is the event's JSON, serialized.
    Event { name: String, payload: String },

    /// (minor >= 2, app) A call into the daemon's core logic (sessions history/search/export, schedules,
    /// preferences). `method` is a dotted name (`sessions.search`, `schedules.save`, ...), `params` a JSON
    /// string. Answered with [`Control::RpcReply`] carrying the same `req`, out of order: a slow call
    /// (content search) never blocks the connection's other requests.
    Rpc { req: u64, method: String, params: String },
    /// Reply to [`Control::Rpc`]: `ok` with the JSON `result`, or not ok with a human-readable message.
    RpcReply { req: u64, ok: bool, result: String },
    /// (minor >= 2, app) Asks the daemon to stop a running [`Control::Rpc`]; its reply still arrives
    /// (partial result or a "cancelled" error). No reply of its own ([`Control::Ok`] is sent).
    RpcCancel { req: u64 },

    /// (minor >= 3, app) "Restart sessions now" (AC19): the daemon records every live session's folder
    /// and Claude session id (the resume plan, kept until `upgrade.resume_done`), ends the sessions,
    /// answers [`Control::Upgrading`], and exits so launchd starts the new build. The connection then
    /// closes; reconnect and read the plan with the `upgrade.resume_plan` rpc. Also sent muyad -> ptyd.
    Upgrade,
    /// Reply to [`Control::Upgrade`]: the plan, and whether ptyd is restarting too (false: the ptyd is
    /// too old to be told, the app restarts it through launchd).
    Upgrading { plan: Vec<LiveSession>, ptyd_restarting: bool },

    /// (minor >= 4, muyad -> ptyd) `cdhash`: 40 hex. Replies: `HandoffRefused`, or `HandoffStarting` then either the
    /// link closing (new image runs) or a second message `HandoffRefused { ExecFailed }` (the exec can fail after it).
    Handoff {
        exe: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cdhash: Option<String>,
    },
    HandoffStarting { sessions: u32, schema: u16 },
    HandoffRefused {
        reason: HandoffRefusal,
        /// Free text for logs and `upgrade.status.last_handoff_refused`; never terminal content.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
    },
    /// (minor >= 4) `snapshot` is base64 ([`b64_encode`]): JSON number arrays would not fit [`MAX_FRAME`].
    Park { uuid: String, seq: u64, snapshot: String },
    Unpark { uuid: String },
    Parked { seq: u64, snapshot: String },
    NotParked,

    /// (minor >= 5, muyad -> ptyd, role Muyad) Lists one protected folder (`documents` | `desktop` | `downloads`) of the
    /// account's home from inside ptyd, so macOS attributes the access to the process that parents every shell.
    /// Answered at once with [`Control::Ok`]; the answer follows later as [`Control::FolderProbeResult`].
    FolderProbe { folder: String },
    /// (minor >= 5, ptyd -> the requesting muyad connection only) Unsolicited, like `Exited`. `status` is one of
    /// [`PROBE_STATUSES`]; `bundle_id` is the daemon's own embedded identity.
    FolderProbeResult { folder: String, status: String, bundle_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Control(Control),
    Output { session: u64, seq: u64, data: Vec<u8> },
    Input { session: u64, data: Vec<u8> },
}

#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    TooLarge(usize),
    Empty,
    UnknownKind(u8),
    Truncated,
    Json(String),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for DecodeError {}

impl Frame {
    /// The frame with its length prefix, ready to write. Output/Input data must fit
    /// [`MAX_FRAME`]; use [`output_frames`] for arbitrary sizes.
    pub fn encode(&self) -> Vec<u8> {
        self.try_encode().unwrap_or_else(|n| panic!("frame body {n} > MAX_FRAME"))
    }

    /// Like [`Frame::encode`], but an oversize body is an `Err(body length)` instead of a panic. Use it where the
    /// size comes from outside (events carrying a peer's text).
    pub fn try_encode(&self) -> Result<Vec<u8>, usize> {
        let mut body = Vec::new();
        match self {
            Frame::Control(c) => {
                body.push(KIND_CONTROL);
                body.extend(serde_json::to_vec(c).expect("control messages serialize"));
            }
            Frame::Output { session, seq, data } => {
                body.push(KIND_OUTPUT);
                body.extend(session.to_be_bytes());
                body.extend(seq.to_be_bytes());
                body.extend(data);
            }
            Frame::Input { session, data } => {
                body.push(KIND_INPUT);
                body.extend(session.to_be_bytes());
                body.extend(data);
            }
        }
        if body.len() > MAX_FRAME {
            return Err(body.len());
        }
        let mut out = Vec::with_capacity(4 + body.len());
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
        Ok(out)
    }

    pub fn decode_body(body: &[u8]) -> Result<Frame, DecodeError> {
        let (&kind, rest) = body.split_first().ok_or(DecodeError::Empty)?;
        let u64_at = |b: &[u8], at: usize| -> Result<u64, DecodeError> {
            b.get(at..at + 8).map(|s| u64::from_be_bytes(s.try_into().unwrap())).ok_or(DecodeError::Truncated)
        };
        match kind {
            KIND_CONTROL => serde_json::from_slice(rest).map(Frame::Control).map_err(|e| DecodeError::Json(e.to_string())),
            KIND_OUTPUT => Ok(Frame::Output { session: u64_at(rest, 0)?, seq: u64_at(rest, 8)?, data: rest[16..].to_vec() }),
            KIND_INPUT => Ok(Frame::Input { session: u64_at(rest, 0)?, data: rest[8..].to_vec() }),
            k => Err(DecodeError::UnknownKind(k)),
        }
    }
}

/// Splits output into frames of at most [`CHUNK`] bytes, numbering each from `seq`.
pub fn output_frames(session: u64, mut seq: u64, data: &[u8]) -> Vec<Frame> {
    data.chunks(CHUNK)
        .map(|c| {
            let f = Frame::Output { session, seq, data: c.to_vec() };
            seq += c.len() as u64;
            f
        })
        .collect()
}

/// Incremental decoder for a byte stream (works with partial reads and non-blocking sockets).
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next complete frame, `Ok(None)` if more bytes are needed. After an error the stream
    /// is unusable and the connection must be closed.
    pub fn next_frame(&mut self) -> Result<Option<Frame>, DecodeError> {
        if self.buf.len() < 4 {
            return Ok(None);
        }
        let len = u32::from_be_bytes(self.buf[..4].try_into().unwrap()) as usize;
        if len > MAX_FRAME {
            return Err(DecodeError::TooLarge(len));
        }
        if self.buf.len() < 4 + len {
            return Ok(None);
        }
        let frame = Frame::decode_body(&self.buf[4..4 + len]);
        self.buf.drain(..4 + len);
        frame.map(Some)
    }
}

/// What a message needs of the connection's announced minor (the daemon enforces it, so an app that
/// negotiated down never relies on a message the other build does not know).
pub fn min_minor(c: &Control) -> u16 {
    match c {
        Control::Detach { .. } => MINOR_DETACH,
        Control::Rpc { .. } | Control::RpcReply { .. } | Control::RpcCancel { .. } => MINOR_RPC,
        Control::Upgrade | Control::Upgrading { .. } => MINOR_UPGRADE,
        Control::Handoff { .. }
        | Control::HandoffStarting { .. }
        | Control::HandoffRefused { .. }
        | Control::Park { .. }
        | Control::Unpark { .. }
        | Control::Parked { .. }
        | Control::NotParked => MINOR_HANDOFF,
        Control::FolderProbe { .. } | Control::FolderProbeResult { .. } => MINOR_FOLDER_ACCESS,
        Control::Resized { .. } => MINOR_RESIZED,
        _ => 0,
    }
}

/// Server side of the handshake: the reply to a client's hello (no session list on a version error).
pub fn negotiate(hello: &Control, server_build: &str) -> Control {
    negotiate_with(hello, server_build, Vec::new)
}

/// [`negotiate`] with the live sessions a version error reports (`sessions` runs only then).
pub fn negotiate_with(hello: &Control, server_build: &str, sessions: impl FnOnce() -> Vec<LiveSession>) -> Control {
    match hello {
        Control::Hello { major, minor, .. } if *major == PROTO_MAJOR && *minor >= MINOR_FLOOR => {
            Control::Welcome { major: PROTO_MAJOR, minor: PROTO_MINOR, server_build: server_build.to_owned() }
        }
        Control::Hello { major, minor, build, .. } => Control::Error {
            code: ErrorCode::Incompatible,
            message: format!("protocol {major}.{minor} is not compatible with {PROTO_MAJOR}.{PROTO_MINOR}"),
            detail: Some(Box::new(Incompat {
                daemon: Version { major: PROTO_MAJOR, minor: PROTO_MINOR, build: server_build.to_owned() },
                client: Version { major: *major, minor: *minor, build: build.clone() },
                required: Version { major: PROTO_MAJOR, minor: MINOR_FLOOR, build: server_build.to_owned() },
                speak: Version { major: PROTO_MAJOR, minor: PROTO_MINOR, build: server_build.to_owned() },
                sessions: sessions(),
            })),
        },
        _ => Control::Error { code: ErrorCode::BadRequest, message: "expected hello".into(), detail: None },
    }
}

/// The minor a hello announces (0 for anything else).
pub fn hello_minor(hello: &Control) -> u16 {
    match hello {
        Control::Hello { minor, .. } => *minor,
        _ => 0,
    }
}

/// The `BadRequest` a daemon answers when a message needs a newer minor than the client announced.
pub fn needs_minor(c: &Control, announced: u16) -> Option<Control> {
    let need = min_minor(c);
    (announced < need).then(|| Control::Error {
        code: ErrorCode::BadRequest,
        message: format!("this message needs protocol minor {need}; the connection announced {announced}"),
        detail: None,
    })
}

/// Socket buffer for the daemon links. macOS gives Unix sockets 8 KB by default
/// (net.local.stream.sendspace); with 100 sessions streaming through one ptyd->muyad link the
/// pump threads queued behind each other and a keystroke echo waited up to 50 ms (muya-load).
pub const LINK_BUFFER: libc::c_int = 1 << 20;

/// Sets [`LINK_BUFFER`] for sending and receiving on a daemon link socket (best effort).
pub fn tune_link(fd: std::os::fd::RawFd) {
    for opt in [libc::SO_SNDBUF, libc::SO_RCVBUF] {
        let v = LINK_BUFFER;
        unsafe { libc::setsockopt(fd, libc::SOL_SOCKET, opt, (&v as *const libc::c_int).cast(), std::mem::size_of::<libc::c_int>() as libc::socklen_t) };
    }
}

/// The build string a daemon announces: the crate version, plus `+<product version>` when the release script stamped one
/// (`MUYA_PRODUCT_VERSION` at compile time). The app compares the product part with its own bundle's version to notice a
/// daemon that predates it: same protocol, different program.
pub fn build_id(pkg: &str, product: Option<&str>) -> String {
    match product.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => format!("{pkg}+{p}"),
        None => pkg.to_owned(),
    }
}

/// PRD §2.1 binds one textual form, so a uuid compares equal across app, muyad, ptyd and the registry.
pub fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            14 => *c == b'4',
            19 => matches!(c, b'8' | b'9' | b'a' | b'b'),
            _ => c.is_ascii_digit() || (b'a'..=b'f').contains(c),
        })
}

/// No uuid crate (PRD §2.1): the caller supplies the random bytes.
pub fn uuid_v4_from(mut r: [u8; 16]) -> String {
    r[6] = (r[6] & 0x0f) | 0x40;
    r[8] = (r[8] & 0x3f) | 0x80;
    let h = hex(&r);
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// A parked snapshot is up to 8 MiB; as a JSON number array it would not fit [`MAX_FRAME`].
pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { B64[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if b.len() % 4 != 0 {
        return None;
    }
    let val = |c: u8| B64.iter().position(|&x| x == c).map(|v| v as u32);
    let mut out = Vec::with_capacity(b.len() / 4 * 3);
    for (k, q) in b.chunks(4).enumerate() {
        let last = k == b.len() / 4 - 1;
        let pad = q.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return None;
        }
        let mut n = 0u32;
        for &c in &q[..4 - pad] {
            n = n << 6 | val(c)?;
        }
        n <<= 6 * pad as u32;
        out.extend_from_slice(&n.to_be_bytes()[1..4 - pad]);
    }
    Some(out)
}

pub fn hello(role: Role, build: &str) -> Control {
    Control::Hello { major: PROTO_MAJOR, minor: PROTO_MINOR, role, build: build.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_id_carries_the_product_version_when_stamped() {
        assert_eq!(build_id("0.1.0", Some("4.1.24")), "0.1.0+4.1.24");
        assert_eq!(build_id("0.1.0", None), "0.1.0");
        assert_eq!(build_id("0.1.0", Some(" ")), "0.1.0");
    }

    fn roundtrip(f: Frame) {
        let mut d = Decoder::default();
        d.push(&f.encode());
        assert_eq!(d.next_frame().unwrap(), Some(f));
        assert_eq!(d.next_frame().unwrap(), None);
    }

    #[test]
    fn frames_roundtrip() {
        roundtrip(Frame::Control(hello(Role::Muyad, "test")));
        roundtrip(Frame::Control(Control::Sessions {
            sessions: vec![SessionInfo { id: 3, pid: 42, cols: 80, rows: 24, end_seq: 9, exited: Some(0), cwd: "/w".into(), uuid: None }],
        }));
        roundtrip(Frame::Output { session: 7, seq: u64::MAX - 5, data: "\x1b[31mş\0".as_bytes().to_vec() });
        roundtrip(Frame::Input { session: 1, data: vec![] });
    }

    #[test]
    fn decoder_handles_byte_by_byte_and_back_to_back_frames() {
        let a = Frame::Output { session: 1, seq: 0, data: b"hello".to_vec() };
        let b = Frame::Control(Control::List);
        let bytes = [a.encode(), b.encode()].concat();
        let mut d = Decoder::default();
        let mut got = Vec::new();
        for byte in bytes {
            d.push(&[byte]);
            while let Some(f) = d.next_frame().unwrap() {
                got.push(f);
            }
        }
        assert_eq!(got, vec![a, b]);
    }

    #[test]
    fn try_encode_reports_an_oversize_body_instead_of_panicking() {
        let big = Frame::Control(Control::Event { name: "e".into(), payload: "x".repeat(MAX_FRAME) });
        assert!(big.try_encode().is_err());
        let small = Frame::Control(Control::Event { name: "e".into(), payload: "x".into() });
        assert_eq!(small.try_encode().unwrap(), small.encode());
    }

    #[test]
    fn oversized_frame_is_rejected_before_buffering_it() {
        let mut d = Decoder::default();
        d.push(&((MAX_FRAME + 1) as u32).to_be_bytes());
        assert_eq!(d.next_frame(), Err(DecodeError::TooLarge(MAX_FRAME + 1)));
    }

    #[test]
    fn large_output_is_chunked_with_contiguous_sequence_numbers() {
        let data = vec![7u8; CHUNK * 2 + 10];
        let frames = output_frames(4, 100, &data);
        assert_eq!(frames.len(), 3);
        let mut expect = 100;
        for f in &frames {
            let Frame::Output { seq, data, .. } = f else { panic!() };
            assert_eq!(*seq, expect);
            expect += data.len() as u64;
        }
        assert_eq!(expect, 100 + data.len() as u64);
    }

    /// AC5: one major version off -> typed error; an N-1 minor client works.
    #[test]
    fn handshake_major_must_match_minor_may_differ() {
        let ok = negotiate(&Control::Hello { major: PROTO_MAJOR, minor: PROTO_MINOR.wrapping_sub(1), role: Role::App, build: "old".into() }, "srv");
        assert!(matches!(ok, Control::Welcome { major: PROTO_MAJOR, .. }));
        for major in [PROTO_MAJOR - 1, PROTO_MAJOR + 1] {
            let err = negotiate(&Control::Hello { major, minor: 0, role: Role::App, build: "x".into() }, "srv");
            assert!(matches!(err, Control::Error { code: ErrorCode::Incompatible, .. }), "{err:?}");
        }
        assert!(matches!(negotiate(&Control::List, "srv"), Control::Error { code: ErrorCode::BadRequest, .. }));
    }

    /// Wire format is part of the contract: a v1 hello must keep this exact JSON.
    #[test]
    fn hello_wire_format_is_stable() {
        let json = serde_json::to_string(&hello(Role::Muyad, "b")).unwrap();
        assert_eq!(json, r#"{"type":"hello","major":1,"minor":6,"role":"muyad","build":"b"}"#);
    }

    #[test]
    fn resized_needs_minor_6_and_has_a_stable_shape() {
        let c = Control::Resized { id: 3, cols: 100, rows: 30 };
        assert_eq!((PROTO_MINOR, min_minor(&c)), (6, 6));
        assert_eq!(serde_json::to_string(&c).unwrap(), r#"{"type":"resized","id":3,"cols":100,"rows":30}"#);
        assert_eq!(needs_minor(&c, 5).is_some(), true);
    }

    /// `Detach` is a minor-1 addition: it round-trips, and a minor-0 hello still negotiates.
    #[test]
    fn detach_round_trips_and_minor0_clients_still_negotiate() {
        let f = Frame::Control(Control::Detach { id: 7 });
        assert_eq!(f.encode().len() > 5, true);
        let mut dec = Decoder::default();
        dec.push(&f.encode());
        assert_eq!(dec.next_frame().unwrap(), Some(f));
        assert_eq!(serde_json::to_string(&Control::Detach { id: 7 }).unwrap(), r#"{"type":"detach","id":7}"#);
        let old = Control::Hello { major: PROTO_MAJOR, minor: 0, role: Role::App, build: "old".into() };
        assert!(matches!(negotiate(&old, "srv"), Control::Welcome { minor: PROTO_MINOR, .. }));
        assert!(PROTO_MINOR >= MINOR_DETACH);
    }

    /// `Rpc` is a minor-2 addition: exact wire shape, round trip, and a minor-1 hello still negotiates.
    #[test]
    fn rpc_round_trips_and_minor1_clients_still_negotiate() {
        for c in [
            Control::Rpc { req: 3, method: "sessions.history".into(), params: "{}".into() },
            Control::RpcReply { req: 3, ok: true, result: "[]".into() },
            Control::RpcCancel { req: 3 },
        ] {
            let f = Frame::Control(c);
            let mut dec = Decoder::default();
            dec.push(&f.encode());
            assert_eq!(dec.next_frame().unwrap(), Some(f));
        }
        assert_eq!(
            serde_json::to_string(&Control::Rpc { req: 3, method: "m".into(), params: "{}".into() }).unwrap(),
            r#"{"type":"rpc","req":3,"method":"m","params":"{}"}"#
        );
        assert_eq!(serde_json::to_string(&Control::RpcCancel { req: 9 }).unwrap(), r#"{"type":"rpc_cancel","req":9}"#);
        let old = Control::Hello { major: PROTO_MAJOR, minor: MINOR_DETACH, role: Role::App, build: "old".into() };
        assert!(matches!(negotiate(&old, "srv"), Control::Welcome { minor: PROTO_MINOR, .. }));
    }

    fn live(id: u64, claude: Option<&str>) -> LiveSession {
        LiveSession { id, pid: 100 + id as i32, cwd: "/w".into(), claude_session_id: claude.map(Into::into), exited: None }
    }

    /// AC19: `Upgrade`/`Upgrading` and the version-skew error keep these exact wire shapes and round trip.
    #[test]
    fn upgrade_messages_round_trip_with_stable_shapes() {
        assert_eq!(serde_json::to_string(&Control::Upgrade).unwrap(), r#"{"type":"upgrade"}"#);
        let up = Control::Upgrading { plan: vec![live(2, Some("c-1")), live(3, None)], ptyd_restarting: true };
        assert_eq!(
            serde_json::to_string(&up).unwrap(),
            r#"{"type":"upgrading","plan":[{"id":2,"pid":102,"cwd":"/w","claude_session_id":"c-1"},{"id":3,"pid":103,"cwd":"/w"}],"ptyd_restarting":true}"#
        );
        let err = negotiate_with(&Control::Hello { major: 2, minor: 5, role: Role::App, build: "new".into() }, "old", || vec![live(2, Some("c-1"))]);
        for c in [Control::Upgrade, up, err] {
            let f = Frame::Control(c);
            let mut dec = Decoder::default();
            dec.push(&f.encode());
            assert_eq!(dec.next_frame().unwrap(), Some(f));
        }
        // A plain error keeps the v1 shape: no `detail` key.
        assert_eq!(
            serde_json::to_string(&Control::Error { code: ErrorCode::Refused, message: "m".into(), detail: None }).unwrap(),
            r#"{"type":"error","code":"refused","message":"m"}"#
        );
        // ... and an error without `detail` from an old daemon still parses.
        let old: Control = serde_json::from_str(r#"{"type":"error","code":"incompatible","message":"m"}"#).unwrap();
        assert!(matches!(old, Control::Error { detail: None, .. }));
    }

    /// AC19 / R7 N-1 matrix: every (client, server) version pair gets a Welcome or a typed, detailed
    /// error; the same major always works down to MINOR_FLOOR; a different major reports who runs what.
    #[test]
    fn n_minus_one_matrix_welcome_or_typed_incompat() {
        for major in [PROTO_MAJOR - 1, PROTO_MAJOR, PROTO_MAJOR + 1] {
            for minor in [0, 1, PROTO_MINOR - 1, PROTO_MINOR, PROTO_MINOR + 7] {
                let hello = Control::Hello { major, minor, role: Role::App, build: format!("c{major}.{minor}") };
                match negotiate_with(&hello, "srv", || vec![live(1, Some("id-1")), live(2, None)]) {
                    Control::Welcome { major: m, minor: n, .. } => {
                        assert_eq!((major, m, n), (PROTO_MAJOR, PROTO_MAJOR, PROTO_MINOR));
                        assert!(minor >= MINOR_FLOOR);
                    }
                    Control::Error { code: ErrorCode::Incompatible, detail: Some(d), message } => {
                        assert_ne!(major, PROTO_MAJOR, "{message}");
                        assert_eq!((d.client.major, d.client.minor), (major, minor));
                        assert_eq!(d.client.build, format!("c{major}.{minor}"));
                        assert_eq!((d.daemon.major, d.daemon.minor, d.daemon.build.as_str()), (PROTO_MAJOR, PROTO_MINOR, "srv"));
                        assert_eq!((d.required.major, d.required.minor), (PROTO_MAJOR, MINOR_FLOOR));
                        assert_eq!((d.speak.major, d.speak.minor), (PROTO_MAJOR, PROTO_MINOR));
                        assert_eq!(d.sessions, vec![live(1, Some("id-1")), live(2, None)]);
                    }
                    other => panic!("({major}.{minor}) -> {other:?}"),
                }
            }
        }
        // The session list is only gathered when it is needed.
        let ok = Control::Hello { major: PROTO_MAJOR, minor: 0, role: Role::App, build: "b".into() };
        assert!(matches!(negotiate_with(&ok, "s", || panic!("not needed")), Control::Welcome { .. }));
    }

    /// AC19 "later": the messages a connection may use depend on the minor it announced.
    #[test]
    fn announced_minor_gates_newer_messages() {
        let rpc = Control::Rpc { req: 1, method: "m".into(), params: "{}".into() };
        assert_eq!(min_minor(&Control::List), 0);
        assert_eq!(min_minor(&Control::Key { id: 1, key: "a".into(), mods: 0, text: None }), 0);
        assert_eq!((min_minor(&Control::Detach { id: 1 }), min_minor(&rpc), min_minor(&Control::Upgrade)), (MINOR_DETACH, MINOR_RPC, MINOR_UPGRADE));
        assert!(needs_minor(&Control::List, 0).is_none());
        assert!(needs_minor(&rpc, MINOR_RPC).is_none());
        assert!(matches!(needs_minor(&rpc, 1), Some(Control::Error { code: ErrorCode::BadRequest, .. })));
        assert!(matches!(needs_minor(&Control::Upgrade, 2), Some(Control::Error { code: ErrorCode::BadRequest, .. })));
        assert_eq!(hello_minor(&hello(Role::App, "b")), PROTO_MINOR);
        assert_eq!(hello_minor(&Control::List), 0);
    }

    /// Every `Control` variant that existed at 1.4, with non-trivial field values.
    fn golden_1_4_cases() -> Vec<Control> {
        let session = SessionInfo { id: 3, pid: 99, cols: 80, rows: 24, end_seq: 1234, exited: Some(1), cwd: "/w".into(), uuid: Some("u".into()) };
        let live = LiveSession { id: 3, pid: 99, cwd: "/w".into(), claude_session_id: Some("c".into()), exited: None };
        let ver = |m: u16| Version { major: 1, minor: m, build: "b".into() };
        vec![
            Control::Hello { major: 1, minor: 4, role: Role::Muyad, build: "b".into() },
            Control::Welcome { major: 1, minor: 4, server_build: "b".into() },
            Control::Error { code: ErrorCode::BadRequest, message: "m".into(), detail: None },
            Control::Error {
                code: ErrorCode::Incompatible,
                message: "m".into(),
                detail: Some(Box::new(Incompat { daemon: ver(4), client: ver(0), required: ver(0), speak: ver(4), sessions: vec![live.clone()] })),
            },
            Control::Spawn { argv: vec!["sh".into()], cwd: "/w".into(), env: vec![("A".into(), "B".into())], cols: 80, rows: 24, uuid: Some("u".into()) },
            Control::Spawn { argv: vec!["sh".into()], cwd: "/w".into(), env: vec![], cols: 80, rows: 24, uuid: None },
            Control::Spawned { id: 3, pid: 99 },
            Control::List,
            Control::Sessions { sessions: vec![session] },
            Control::Attach { id: 3 },
            Control::Attached { id: 3, start_seq: 1, end_seq: 9, modes: "m".into() },
            Control::Detach { id: 3 },
            Control::Resize { id: 3, cols: 100, rows: 30 },
            Control::Resync { id: 3 },
            Control::Signal { id: 3, signal: 15 },
            Control::Close { id: 3 },
            Control::Key { id: 3, key: "enter".into(), mods: MOD_CTRL, text: Some("t".into()) },
            Control::Key { id: 3, key: "a".into(), mods: 0, text: None },
            Control::Paste { id: 3, text: "p".into() },
            Control::Mouse { id: 3, col: 1, row: 2, button: "left".into(), action: "press".into(), mods: 0 },
            Control::Inspect { id: 3 },
            Control::Inspected { modes: "m".into(), fingerprint: "f".into(), screen: "s".into() },
            Control::Ok,
            Control::Exited { id: 3, status: 0 },
            Control::Screen { id: 3, state: "{}".into() },
            Control::Event { name: "n".into(), payload: "{}".into() },
            Control::Rpc { req: 7, method: "a.b".into(), params: "{}".into() },
            Control::RpcReply { req: 7, ok: true, result: "{}".into() },
            Control::RpcCancel { req: 7 },
            Control::Upgrade,
            Control::Upgrading { plan: vec![live], ptyd_restarting: true },
            Control::Handoff { exe: "/A/muya-ptyd".into(), cdhash: Some("00".repeat(20)) },
            Control::Handoff { exe: "/A/muya-ptyd".into(), cdhash: None },
            Control::HandoffStarting { sessions: 3, schema: 1 },
            Control::HandoffRefused { reason: HandoffRefusal::Busy, detail: "d".into() },
            Control::HandoffRefused { reason: HandoffRefusal::ExecFailed, detail: String::new() },
            Control::Park { uuid: "u".into(), seq: 7, snapshot: "AAE=".into() },
            Control::Unpark { uuid: "u".into() },
            Control::Parked { seq: 7, snapshot: "AAE=".into() },
            Control::NotParked,
        ]
    }

    /// AC23: every 1.4 frame serializes byte-identically (fixture generated from the 1.4 code, one JSON per line).
    #[test]
    fn every_1_4_control_serializes_byte_identically() {
        let fixture: Vec<&str> = include_str!("../tests/fixtures/golden_1_4.jsonl").lines().collect();
        let cases = golden_1_4_cases();
        assert_eq!(fixture.len(), cases.len());
        for (c, want) in cases.iter().zip(fixture) {
            assert_eq!(serde_json::to_string(c).unwrap(), want);
            assert_eq!(&serde_json::from_str::<Control>(want).unwrap(), c);
        }
    }

    /// AC10: 1.4 wire shapes (PRD update-keeps-sessions §2.1). These are frozen once released.
    /// AC1: the folder probe pair is a 1.5 message and has a stable shape.
    #[test]
    fn folder_probe_pair_needs_minor_5_and_has_stable_shapes() {
        let probe = Control::FolderProbe { folder: "documents".into() };
        let result = Control::FolderProbeResult { folder: "desktop".into(), status: "granted".into(), bundle_id: "com.staunch.muya.ptyd".into() };
        assert_eq!(min_minor(&probe), 5);
        assert_eq!(min_minor(&result), 5);
        assert_eq!(serde_json::to_string(&probe).unwrap(), r#"{"type":"folder_probe","folder":"documents"}"#);
        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            r#"{"type":"folder_probe_result","folder":"desktop","status":"granted","bundle_id":"com.staunch.muya.ptyd"}"#
        );
        for c in [probe, result] {
            roundtrip(Frame::Control(c.clone()));
            assert!(matches!(needs_minor(&c, MINOR_HANDOFF), Some(Control::Error { code: ErrorCode::BadRequest, .. })));
            assert!(needs_minor(&c, MINOR_FOLDER_ACCESS).is_none());
        }
    }

    #[test]
    fn handoff_messages_have_stable_wire_shapes() {
        let cases: Vec<(Control, &str)> = vec![
            (
                Control::Handoff { exe: "/A/muya-ptyd".into(), cdhash: Some("00ff".repeat(10)) },
                r#"{"type":"handoff","exe":"/A/muya-ptyd","cdhash":"00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff"}"#,
            ),
            (Control::Handoff { exe: "/A/muya-ptyd".into(), cdhash: None }, r#"{"type":"handoff","exe":"/A/muya-ptyd"}"#),
            (Control::HandoffStarting { sessions: 3, schema: 1 }, r#"{"type":"handoff_starting","sessions":3,"schema":1}"#),
            (
                Control::HandoffRefused { reason: HandoffRefusal::VerifyFailed, detail: "schema 9".into() },
                r#"{"type":"handoff_refused","reason":"verify_failed","detail":"schema 9"}"#,
            ),
            (Control::HandoffRefused { reason: HandoffRefusal::Busy, detail: String::new() }, r#"{"type":"handoff_refused","reason":"busy"}"#),
            (Control::Park { uuid: "u".into(), seq: 7, snapshot: "AAE=".into() }, r#"{"type":"park","uuid":"u","seq":7,"snapshot":"AAE="}"#),
            (Control::Unpark { uuid: "u".into() }, r#"{"type":"unpark","uuid":"u"}"#),
            (Control::Parked { seq: 7, snapshot: "AAE=".into() }, r#"{"type":"parked","seq":7,"snapshot":"AAE="}"#),
            (Control::NotParked, r#"{"type":"not_parked"}"#),
        ];
        for (c, json) in cases {
            assert_eq!(serde_json::to_string(&c).unwrap(), json);
            assert_eq!(serde_json::from_str::<Control>(json).unwrap(), c);
            roundtrip(Frame::Control(c.clone()));
            assert_eq!(min_minor(&c), MINOR_HANDOFF, "{c:?}");
            assert!(matches!(needs_minor(&c, MINOR_UPGRADE), Some(Control::Error { code: ErrorCode::BadRequest, .. })));
            assert!(needs_minor(&c, MINOR_HANDOFF).is_none());
        }
        let reasons = [
            (HandoffRefusal::NotSigned, "not_signed"),
            (HandoffRefusal::CdhashMismatch, "cdhash_mismatch"),
            (HandoffRefusal::SchemaMismatch, "schema_mismatch"),
            (HandoffRefusal::ProbeFailed, "probe_failed"),
            (HandoffRefusal::VerifyFailed, "verify_failed"),
            (HandoffRefusal::ExecFailed, "exec_failed"),
            (HandoffRefusal::Busy, "busy"),
        ];
        for (r, name) in reasons {
            assert_eq!(serde_json::to_string(&r).unwrap(), format!("\"{name}\""));
        }
        assert_eq!(serde_json::to_string(&ErrorCode::TooLarge).unwrap(), r#""too_large""#);
        assert_eq!(serde_json::to_string(&ErrorCode::Busy).unwrap(), r#""busy""#);
        assert_eq!(serde_json::from_str::<ErrorCode>(r#""busy""#).unwrap(), ErrorCode::Busy);
        assert!(PROTO_MINOR >= MINOR_HANDOFF);
    }

    /// AC10: without a uuid a message keeps the 1.3 shape byte for byte, so N-1 peers are unaffected.
    #[test]
    fn spawn_and_session_info_uuid_are_optional_and_back_compatible() {
        let u = uuid_v4_from([0xab; 16]);
        let with = Control::Spawn { argv: vec!["/bin/sh".into()], cwd: "/w".into(), env: vec![], cols: 80, rows: 24, uuid: Some(u.clone()) };
        assert_eq!(
            serde_json::to_string(&with).unwrap(),
            format!(r#"{{"type":"spawn","argv":["/bin/sh"],"cwd":"/w","env":[],"cols":80,"rows":24,"uuid":"{u}"}}"#)
        );
        let old = r#"{"type":"spawn","argv":["/bin/sh"],"cwd":"/w","env":[],"cols":80,"rows":24}"#;
        let parsed: Control = serde_json::from_str(old).unwrap();
        assert!(matches!(&parsed, Control::Spawn { uuid: None, .. }));
        assert_eq!(serde_json::to_string(&parsed).unwrap(), old);
        assert_eq!(min_minor(&with), 0);
        roundtrip(Frame::Control(with));

        let info = SessionInfo { id: 1, pid: 2, cols: 80, rows: 24, end_seq: 5, exited: None, cwd: "/w".into(), uuid: Some(u.clone()) };
        assert_eq!(
            serde_json::to_string(&info).unwrap(),
            format!(r#"{{"id":1,"pid":2,"cols":80,"rows":24,"end_seq":5,"exited":null,"cwd":"/w","uuid":"{u}"}}"#)
        );
        let old_info: SessionInfo = serde_json::from_str(r#"{"id":1,"pid":2,"cols":80,"rows":24,"end_seq":5,"exited":null,"cwd":"/w"}"#).unwrap();
        assert_eq!(old_info.uuid, None);
        // A 1.4 message read by a 1.3 build: serde ignores the unknown field (simulated with a struct of the old shape).
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct OldInfo {
            id: u64,
            pid: i32,
            cols: u16,
            rows: u16,
            end_seq: u64,
            exited: Option<i32>,
            #[serde(default)]
            cwd: String,
        }
        assert!(serde_json::from_str::<OldInfo>(&serde_json::to_string(&info).unwrap()).is_ok());
    }

    #[test]
    fn uuid_v4_format_is_the_bound_representation() {
        let u = uuid_v4_from([0u8; 16]);
        assert_eq!(u, "00000000-0000-4000-8000-000000000000");
        assert!(is_uuid(&u));
        assert!(is_uuid(&uuid_v4_from([0xff; 16])));
        for bad in ["", "00000000-0000-4000-8000-00000000000", "00000000-0000-3000-8000-000000000000", "00000000-0000-4000-c000-000000000000", "ABCDEF00-0000-4000-8000-000000000000", "00000000x0000-4000-8000-000000000000"] {
            assert!(!is_uuid(bad), "{bad}");
        }
    }

    #[test]
    fn hex_and_base64_round_trip() {
        assert_eq!(hex(&[0, 0xab, 0x10]), "00ab10");
        assert_eq!(unhex("00ab10"), Some(vec![0, 0xab, 0x10]));
        assert_eq!(unhex("0"), None);
        assert_eq!(unhex("zz"), None);
        for (raw, enc) in [(&b""[..], ""), (b"f", "Zg=="), (b"fo", "Zm8="), (b"foo", "Zm9v"), (b"foob", "Zm9vYg=="), (b"fooba", "Zm9vYmE="), (b"foobar", "Zm9vYmFy")] {
            assert_eq!(b64_encode(raw), enc);
            assert_eq!(b64_decode(enc).as_deref(), Some(raw));
        }
        let all: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        assert_eq!(b64_decode(&b64_encode(&all)), Some(all));
        for bad in ["Zg=", "Z===", "Zg==Zg==", "Zm9!"] {
            assert_eq!(b64_decode(bad), None, "{bad}");
        }
    }

    /// AC5 fuzz: arbitrary bytes, fed in arbitrary splits, never panic. The default run is short;
    /// `MUYA_FUZZ_SECS=600 cargo test -p muya-proto fuzz -- --ignored` runs the 10-minute target.
    #[test]
    fn fuzz_decoder_short() {
        fuzz_for(std::time::Duration::from_secs(2));
    }

    #[test]
    #[ignore]
    fn fuzz_decoder_long() {
        let secs = std::env::var("MUYA_FUZZ_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(600);
        fuzz_for(std::time::Duration::from_secs(secs));
    }

    fn fuzz_for(time: std::time::Duration) {
        let seeds: Vec<Vec<u8>> = vec![
            Frame::Control(hello(Role::App, "seed")).encode(),
            Frame::Output { session: 1, seq: 2, data: b"abc".to_vec() }.encode(),
            Frame::Control(Control::Attached { id: 1, start_seq: 0, end_seq: 9, modes: "2004=1".into() }).encode(),
            Frame::Control(Control::Detach { id: 1 }).encode(),
            Frame::Control(Control::Upgrade).encode(),
            Frame::Control(Control::Handoff { exe: "/x".into(), cdhash: Some("ab".into()) }).encode(),
            Frame::Control(Control::HandoffRefused { reason: HandoffRefusal::ExecFailed, detail: "d".into() }).encode(),
            Frame::Control(Control::Upgrading { plan: vec![live(1, Some("abc"))], ptyd_restarting: true }).encode(),
            Frame::Control(negotiate(&Control::Hello { major: 9, minor: 0, role: Role::App, build: "x".into() }, "s")).encode(),
        ];
        let mut rng = 0x2545F4914F6CDD1Du64;
        let mut next = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let start = std::time::Instant::now();
        let mut cases = 0u64;
        while start.elapsed() < time {
            // Mutate a seed or produce noise, sometimes with a small valid length prefix.
            let mut input = if next() % 3 == 0 {
                (0..(next() % 64)).map(|_| next() as u8).collect::<Vec<u8>>()
            } else {
                let mut s = seeds[(next() % seeds.len() as u64) as usize].clone();
                for _ in 0..(next() % 4) {
                    let i = (next() as usize) % s.len();
                    s[i] = next() as u8;
                }
                s
            };
            if next() % 5 == 0 {
                input.truncate((next() as usize) % (input.len() + 1));
            }
            let mut d = Decoder::default();
            let mut i = 0;
            while i < input.len() {
                let n = 1 + (next() as usize) % 8;
                d.push(&input[i..(i + n).min(input.len())]);
                i += n;
                loop {
                    match d.next_frame() {
                        Ok(Some(_)) => continue,
                        Ok(None) | Err(_) => break,
                    }
                }
            }
            cases += 1;
        }
        assert!(cases > 1000, "fuzz ran only {cases} cases");
    }
}

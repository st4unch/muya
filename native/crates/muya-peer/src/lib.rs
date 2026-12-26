//! Per-socket peer gate (PRD §5 "Peer identity", D10; proven in Faz 0 S2).
//!
//! - Each socket accepts exactly one code-signing identifier, signed by our own Team ID, checked
//!   on the peer's audit token (no PID-reuse race).
//! - The ptyd and client sockets also refuse peers whose session id belongs to a PTY session
//!   ptyd owns (shells, `claude`, agents; survives double-forks). The broker socket must not use
//!   that rule: the `muya-mcp` sidecar legitimately runs inside a session.
//! - The signature check costs ~1.5 ms (S2), so it runs once per connection; connections stay open.
//!
//! Development builds: when this process itself carries no Team ID (unsigned `cargo build`), no
//! peer can be verified, so same-user peers are accepted instead and the result says so. A signed
//! build never takes that path.

use core_foundation::base::TCFType;
use core_foundation::data::CFData;
use core_foundation::dictionary::CFDictionaryRef;
use core_foundation::string::{CFString, CFStringRef};
use security_framework::os::macos::code_signing::{Flags, GuestAttributes, SecCode, SecRequirement};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::OnceLock;
use std::time::Instant;

pub mod folder_probe;

#[cfg(not(feature = "e2e"))]
pub const APP_ID: &str = "com.staunch.muya";
/// The beta / bridge app's id. Muya 5 itself connects as `APP_ID` (it has classic's identity); this one stays accepted for the published beta apps.
#[cfg(not(feature = "e2e"))]
pub const APP_NATIVE_ID: &str = "com.staunch.muya.native";
#[cfg(not(feature = "e2e"))]
pub const PTYD_ID: &str = "com.staunch.muya.ptyd";
#[cfg(not(feature = "e2e"))]
pub const MUYAD_ID: &str = "com.staunch.muya.muyad";
#[cfg(not(feature = "e2e"))]
pub const SIDECAR_ID: &str = "com.staunch.muya.mcp";
#[cfg(not(feature = "e2e"))]
pub const MUYACTL_ID: &str = "com.staunch.muya.muyactl";

// D17: whole literals, not prefix + suffix, so `strings` on either build shows which namespace it carries.
#[cfg(feature = "e2e")]
pub const APP_ID: &str = "com.staunch.muya.e2e";
#[cfg(feature = "e2e")]
pub const APP_NATIVE_ID: &str = "com.staunch.muya.e2e.native";
#[cfg(feature = "e2e")]
pub const PTYD_ID: &str = "com.staunch.muya.e2e.ptyd";
#[cfg(feature = "e2e")]
pub const MUYAD_ID: &str = "com.staunch.muya.e2e.muyad";
#[cfg(feature = "e2e")]
pub const SIDECAR_ID: &str = "com.staunch.muya.e2e.mcp";
#[cfg(feature = "e2e")]
pub const MUYACTL_ID: &str = "com.staunch.muya.e2e.muyactl";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    /// Signature verified against our Team ID and the expected identifier.
    Signed,
    /// This build is unsigned; the peer was only checked to be the same user.
    DevSameUser,
    /// File gone, kernel-valid, cdhash trusted by the caller (D25); only [`verify_with_kernel_fallback`] returns it.
    KernelCdhash,
}

pub type Cdhash = [u8; 20];

#[derive(Debug, Clone)]
pub struct Peer {
    pub pid: i32,
    pub uid: u32,
    pub sid: i32,
    pub trust: Trust,
    /// The signing identifier the peer's signature satisfied; only [`Trust::Signed`] has one.
    pub identifier: Option<String>,
    pub check_us: u128,
}

/// Verifies the peer on `stream`. `identifiers` lists the signing identifiers this socket accepts;
/// peers whose session id is in `refused_sids` are refused (pass `None` on the broker socket).
pub fn verify(stream: &UnixStream, identifiers: &[&str], refused_sids: Option<&[i32]>) -> Result<Peer, String> {
    let start = Instant::now();
    let token = audit_token(stream).map_err(|e| format!("no peer audit token: {e}"))?;
    // audit_token_t is eight u32s: val[1] = euid, val[5] = pid.
    let word = |i: usize| u32::from_ne_bytes(token[i * 4..i * 4 + 4].try_into().unwrap());
    let (uid, pid) = (word(1), word(5) as i32);
    if uid != unsafe { libc::getuid() } {
        return Err(format!("peer pid {pid} belongs to another user"));
    }
    let sid = unsafe { libc::getsid(pid) };
    if let Some(sids) = refused_sids {
        // Fail closed: an unreadable session id means we cannot prove the peer is outside a PTY.
        if sid == -1 {
            return Err(format!("peer pid {pid}: session id unreadable, refusing"));
        }
        if let Some(why) = refuse_reason(pid, sids) {
            return Err(why);
        }
    }
    let Some(team) = own_team() else {
        return Ok(Peer { pid, uid, sid, trust: Trust::DevSameUser, identifier: None, check_us: start.elapsed().as_micros() });
    };
    let data = CFData::from_buffer(&token);
    let mut attrs = GuestAttributes::new();
    attrs.set_audit_token(data.as_concrete_TypeRef());
    let code = SecCode::copy_guest_with_attribues(None, &attrs, Flags::NONE).map_err(|e| format!("peer pid {pid} has no code object: {e}"))?;
    for id in identifiers {
        let req: SecRequirement = format!(r#"anchor apple generic and identifier "{id}" and certificate leaf[subject.OU] = "{team}""#)
            .parse()
            .map_err(|e| format!("bad requirement: {e}"))?;
        if code.check_validity(Flags::NONE, &req).is_ok() {
            return Ok(Peer { pid, uid, sid, trust: Trust::Signed, identifier: Some((*id).to_owned()), check_us: start.elapsed().as_micros() });
        }
    }
    Err(format!("peer pid {pid} is not one of {identifiers:?} signed by our team"))
}

/// Parent pid of `pid` (macOS `proc_pidinfo`), `None` when unreadable.
fn ppid_of(pid: i32) -> Option<i32> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let rc = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) };
    (rc == size).then_some(info.pbi_ppid as i32)
}

/// Walks `pid` and its ancestors; returns the first refused session id found. A child that called
/// `setsid()` gets a fresh session id, but its parent chain still reaches the PTY session, so the
/// ancestry walk catches it. An unreadable link in the chain ends the walk (it cannot be a PTY
/// descendant if launchd/our own daemons are reached first).
pub fn refused_by_ancestry(pid: i32, refused: &[i32]) -> Option<i32> {
    let mut cur = pid;
    for _ in 0..64 {
        if cur <= 1 {
            return None;
        }
        let sid = unsafe { libc::getsid(cur) };
        if sid != -1 && refused.contains(&sid) {
            return Some(sid);
        }
        if refused.contains(&cur) {
            return Some(cur);
        }
        // Fail closed: a broken link means the walk cannot prove the peer is outside a PTY.
        match ppid_of(cur) {
            Some(p) => cur = p,
            None => return Some(-1),
        }
    }
    // A chain longer than the cap is not something a legitimate peer produces.
    Some(-1)
}

/// True when `pid` has been reparented to launchd (or its parent is unreadable): a daemonised or
/// orphaned process, never a child of the shell/app that started it.
pub fn is_orphan(pid: i32) -> bool {
    ppid_of(pid).is_none_or(|p| p <= 1)
}

/// The kernel's "responsible process" of `pid` (the app the system attributes it to). Unlike the
/// parent pid it is inherited across fork, exec, setsid and reparenting, so a double-fork daemon keeps
/// pointing at whoever started the chain. A process that nobody started (launched by launchd, such as
/// the app from Finder) is responsible for itself. `None` when the call is unavailable or fails.
pub fn responsible_pid(pid: i32) -> Option<i32> {
    type Fn = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;
    static F: OnceLock<Option<Fn>> = OnceLock::new();
    let f = (*F.get_or_init(|| {
        let sym = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"responsibility_get_pid_responsible_for_pid".as_ptr()) };
        (!sym.is_null()).then(|| unsafe { std::mem::transmute::<*mut libc::c_void, Fn>(sym) })
    }))?;
    let r = unsafe { f(pid) };
    (r > 0).then_some(r)
}

/// Trust from the kernel, not from the parent chain (M9). Returns why `pid` must be refused, `None`
/// when it provably does not come from a PTY session of ours. Fails closed.
///
/// 1. Ancestry walk: catches ordinary descendants and a child that called `setsid()`.
/// 2. A launchd-parented (orphan) peer is only legitimate when it is responsible for itself (the app
///    started from Finder/`open`). A PTY child that double-forks and `setsid()`s is reparented to launchd
///    but stays attributed to the process that started the chain, so it is refused, even if it execs a
///    genuine signed Muya binary.
/// 3. Whatever its parentage, a peer attributed to this process (the daemon verifying it) or to a
///    session leader is a descendant of a session.
pub fn refuse_reason(pid: i32, refused: &[i32]) -> Option<String> {
    if let Some(bad) = refused_by_ancestry(pid, refused) {
        return Some(if bad == -1 {
            format!("peer pid {pid}: process chain unreadable, refusing")
        } else {
            format!("peer pid {pid} runs inside PTY session {bad}")
        });
    }
    let resp = responsible_pid(pid);
    if is_orphan(pid) && resp != Some(pid) {
        return Some(format!("peer pid {pid} is a launchd-parented process attributed to {resp:?}, not to itself: refusing"));
    }
    if let Some(r) = resp
        && r != pid
        && (r == std::process::id() as i32 || refused.contains(&r) || refused_by_ancestry(r, refused).is_some())
    {
        return Some(format!("peer pid {pid} is attributed to {r}, which belongs to a PTY session or this daemon: refusing"));
    }
    None
}

#[cfg(test)]
mod ancestry_tests {
    use super::*;
    #[test]
    fn detects_refused_session_through_ancestry() {
        let me = std::process::id() as i32;
        let my_sid = unsafe { libc::getsid(me) };
        assert_eq!(refused_by_ancestry(me, &[my_sid]), Some(my_sid));
        // A parent's session id is found even when the child differs.
        let ppid = ppid_of(me).expect("ppid");
        assert!(ppid > 0);
        assert_eq!(refused_by_ancestry(me, &[999_999]), None);
        // Child that setsid()s still caught via its parent (this process).
        let mut c = std::process::Command::new("/usr/bin/perl")
            .args(["-e", "use POSIX; POSIX::setsid(); sleep 5"]).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let cpid = c.id() as i32;
        let csid = unsafe { libc::getsid(cpid) };
        assert_ne!(csid, my_sid);
        assert!(refused_by_ancestry(cpid, &[my_sid]).is_some());
        let _ = c.kill();
    }

    /// M9: fork, setsid, fork again, parent exits, grandchild execs a program. It is reparented to
    /// launchd with a fresh session, so the ancestry walk alone ends at pid 1 and misses it.
    #[test]
    fn double_fork_setsid_daemon_is_refused_but_the_real_process_is_not() {
        let me = std::process::id() as i32;
        let my_sid = unsafe { libc::getsid(me) };
        let out = std::env::temp_dir().join(format!("muya-peer-df-{me}"));
        let _ = std::fs::remove_file(&out);
        let script = format!(
            "use POSIX; if (fork()==0) {{ POSIX::setsid(); if (fork()==0) {{ open(F,'>{p}.tmp'); print F $$; close F; rename('{p}.tmp','{p}'); exec '/bin/sleep','6'; }} exit 0; }} wait();",
            p = out.display()
        );
        let status = std::process::Command::new("/usr/bin/perl").args(["-e", &script]).status().unwrap();
        assert!(status.success());
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !out.exists() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let pid: i32 = std::fs::read_to_string(&out).expect("daemon pid").trim().parse().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(is_orphan(pid), "the grandchild should be reparented to launchd");
        assert_ne!(unsafe { libc::getsid(pid) }, my_sid, "it must not share our session");
        // The ancestry walk alone cannot see it...
        assert_eq!(refused_by_ancestry(pid, &[my_sid]), None);
        // ...the kernel attribution can.
        let why = refuse_reason(pid, &[my_sid]).expect("double-fork daemon must be refused");
        assert!(why.contains("launchd-parented"), "{why}");
        unsafe { libc::kill(pid, libc::SIGKILL) };
        let _ = std::fs::remove_file(&out);
        // A normal process (this one: not an orphan, outside any listed session) is accepted.
        assert_eq!(refuse_reason(me, &[999_999]), None);
    }

    #[test]
    fn orphans_and_broken_chains_are_flagged() {
        assert!(is_orphan(1));
        assert!(is_orphan(999_999)); // unreadable -> fail closed
        assert!(!is_orphan(std::process::id() as i32) || ppid_of(std::process::id() as i32) == Some(1));
        // A pid that does not exist cannot be proven outside a PTY.
        assert_eq!(refused_by_ancestry(999_999, &[1234]), Some(-1));
    }
}

const CS_OPS_STATUS: u32 = 0;
const CS_OPS_CDHASH: u32 = 5;
const CS_OPS_IDENTITY: u32 = 11;
const CS_VALID: u32 = 0x1;

unsafe extern "C" {
    fn csops(pid: libc::pid_t, ops: u32, useraddr: *mut libc::c_void, usersize: libc::size_t) -> libc::c_int;
    fn csops_audittoken(pid: libc::pid_t, ops: u32, useraddr: *mut libc::c_void, usersize: libc::size_t, token: *const [u8; 32]) -> libc::c_int;
    fn SecStaticCodeCheckValidity(code: *const libc::c_void, flags: u32, requirement: *const libc::c_void) -> i32;
    static kSecCodeInfoUnique: CFStringRef;
}

/// Read through the audit token, not the pid, so a reused pid cannot answer. `identifier` is for logs only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelIdentity {
    pub valid: bool,
    pub cdhash: Option<Cdhash>,
    pub identifier: Option<String>,
}

pub fn kernel_identity(token: &[u8; 32]) -> KernelIdentity {
    let pid = u32::from_ne_bytes(token[20..24].try_into().unwrap()) as libc::pid_t;
    let mut flags = 0u32;
    let valid = unsafe { csops_audittoken(pid, CS_OPS_STATUS, (&mut flags as *mut u32).cast(), 4, token) } == 0 && flags & CS_VALID != 0;
    let mut hash = [0u8; 20];
    let cdhash = (unsafe { csops_audittoken(pid, CS_OPS_CDHASH, hash.as_mut_ptr().cast(), 20, token) } == 0).then_some(hash);
    // CS_OPS_IDENTITY answers an 8-byte blob header (magic, length) followed by the NUL-terminated identifier.
    let mut blob = [0u8; 264];
    let identifier = (unsafe { csops_audittoken(pid, CS_OPS_IDENTITY, blob.as_mut_ptr().cast(), blob.len(), token) } == 0)
        .then(|| blob[8..].split(|b| *b == 0).next().map(|s| String::from_utf8_lossy(s).into_owned()))
        .flatten()
        .filter(|s| !s.is_empty());
    KernelIdentity { valid, cdhash, identifier }
}

pub fn own_cdhash() -> Option<Cdhash> {
    let mut hash = [0u8; 20];
    (unsafe { csops(libc::getpid(), CS_OPS_CDHASH, hash.as_mut_ptr().cast(), 20) } == 0).then_some(hash)
}

/// By pid, so only for a child the caller has not reaped: until then its pid cannot name another process.
pub fn child_identity(pid: libc::pid_t) -> KernelIdentity {
    let mut flags = 0u32;
    let valid = unsafe { csops(pid, CS_OPS_STATUS, (&mut flags as *mut u32).cast(), 4) } == 0 && flags & CS_VALID != 0;
    let mut hash = [0u8; 20];
    let cdhash = (unsafe { csops(pid, CS_OPS_CDHASH, hash.as_mut_ptr().cast(), 20) } == 0).then_some(hash);
    KernelIdentity { valid, cdhash, identifier: None }
}

/// Without a Team ID only the file's own signature is checked: a dev build's linker ad-hoc signature still yields a
/// cdhash, which keeps the handoff's cdhash pin testable unsigned.
pub fn static_cdhash(path: &std::path::Path, identifier: &str, team: Option<&str>) -> Result<Cdhash, String> {
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::url::CFURL;
    use security_framework::os::macos::code_signing::SecStaticCode;
    let url = CFURL::from_path(path, false).ok_or_else(|| format!("{}: not a path", path.display()))?;
    let code = SecStaticCode::from_path(&url, Flags::NONE).map_err(|e| format!("{}: no static code: {e}", path.display()))?;
    match team {
        Some(team) => {
            let req: SecRequirement = format!(r#"anchor apple generic and identifier "{identifier}" and certificate leaf[subject.OU] = "{team}""#)
                .parse()
                .map_err(|e| format!("bad requirement: {e}"))?;
            code.check_validity(Flags::NONE, &req).map_err(|e| format!("{}: not signed as {identifier} by our team: {e}", path.display()))?;
        }
        None => {
            let rc = unsafe { SecStaticCodeCheckValidity(code.as_CFTypeRef(), 0, std::ptr::null()) };
            if rc != 0 {
                return Err(format!("{}: signature invalid (OSStatus {rc})", path.display()));
            }
        }
    }
    let mut info: CFDictionaryRef = std::ptr::null();
    let rc = unsafe { SecCodeCopySigningInformation(code.as_CFTypeRef(), 0, &mut info) };
    if rc != 0 || info.is_null() {
        return Err(format!("{}: no signing information (OSStatus {rc})", path.display()));
    }
    let dict: CFDictionary<CFString, core_foundation::base::CFType> = unsafe { CFDictionary::wrap_under_create_rule(info) };
    let key = unsafe { CFString::wrap_under_get_rule(kSecCodeInfoUnique) };
    let data = dict.find(&key).and_then(|v| v.downcast::<CFData>()).ok_or_else(|| format!("{}: no cdhash", path.display()))?;
    data.bytes().try_into().map_err(|_| format!("{}: cdhash of {} bytes", path.display(), data.len()))
}

/// Static validation needs the running file, so its absence is the only case the kernel fallback may serve.
pub fn file_gone(pid: i32) -> bool {
    let mut buf = vec![0u8; 4 * libc::MAXPATHLEN as usize];
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if n <= 0 {
        return std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT);
    }
    let path = std::path::Path::new(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&buf[..n as usize]));
    matches!(std::fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// D25: kernel strings are unanchored (an ad-hoc binary can claim any identifier), so only a cdhash the caller already
/// trusts (compiled ledger, or the sibling it validated statically) admits a peer whose file is gone.
pub fn fallback_accepts(kernel: &KernelIdentity, ledger: &[Cdhash], sibling: Option<&Cdhash>) -> Result<(), String> {
    if !kernel.valid {
        return Err("the kernel reports the peer's signature invalid".into());
    }
    let Some(h) = kernel.cdhash.as_ref() else { return Err("the kernel reports no cdhash for the peer".into()) };
    if ledger.contains(h) || sibling == Some(h) {
        Ok(())
    } else {
        Err(format!("peer cdhash {} is neither a released build nor the installed sibling", hex20(h)))
    }
}

fn hex20(h: &Cdhash) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

/// A build without a Team ID never reaches the fallback: it behaves exactly as [`verify`] (AC55 f).
pub fn verify_with_kernel_fallback(stream: &UnixStream, identifiers: &[&str], ledger: &[Cdhash], sibling: Option<&Cdhash>) -> Result<Peer, String> {
    let start = Instant::now();
    compose_fallback(verify(stream, identifiers, None), own_team().is_some(), || read_facts(stream, start), ledger, sibling)
}

/// What the D25 fallback rests on, read only after the primary check failed.
#[derive(Debug, Clone)]
pub struct FallbackFacts {
    pub same_uid: bool,
    pub file_gone: bool,
    pub kernel: KernelIdentity,
    pub peer: Peer,
}

fn read_facts(stream: &UnixStream, start: Instant) -> Result<FallbackFacts, String> {
    let token = audit_token(stream).map_err(|e| format!("no peer audit token: {e}"))?;
    let word = |i: usize| u32::from_ne_bytes(token[i * 4..i * 4 + 4].try_into().unwrap());
    let (uid, pid) = (word(1), word(5) as i32);
    let same_uid = uid == unsafe { libc::getuid() };
    let file_gone = same_uid && file_gone(pid);
    let kernel = if file_gone { kernel_identity(&token) } else { KernelIdentity { valid: false, cdhash: None, identifier: None } };
    let peer = Peer { pid, uid, sid: unsafe { libc::getsid(pid) }, trust: Trust::KernelCdhash, identifier: None, check_us: start.elapsed().as_micros() };
    Ok(FallbackFacts { same_uid, file_gone, kernel, peer })
}

/// The fallback decision with its inputs injected, so every branch is testable through a real link. Only an anchored
/// (Team ID) build falls back, and only for a same-user peer whose executable file is gone.
pub fn compose_fallback(primary: Result<Peer, String>, anchored: bool, facts: impl FnOnce() -> Result<FallbackFacts, String>, ledger: &[Cdhash], sibling: Option<&Cdhash>) -> Result<Peer, String> {
    let why = match primary {
        Ok(p) => return Ok(p),
        Err(why) => why,
    };
    if !anchored {
        return Err(why);
    }
    let f = facts()?;
    if !f.same_uid || !f.file_gone {
        return Err(why);
    }
    fallback_accepts(&f.kernel, ledger, sibling).map_err(|e| format!("{why}; file gone and {e}"))?;
    Ok(f.peer)
}

/// The peer's audit token (pid in word 5); muyad keys the handoff latch on the kernel-held cdhash it yields.
pub fn peer_audit_token(stream: &UnixStream) -> std::io::Result<[u8; 32]> {
    audit_token(stream)
}

fn audit_token(stream: &UnixStream) -> std::io::Result<[u8; 32]> {
    let mut token = [0u8; 32];
    let mut len = token.len() as libc::socklen_t;
    let rc = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_LOCAL, libc::LOCAL_PEERTOKEN, token.as_mut_ptr().cast(), &mut len) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(token)
}

unsafe extern "C" {
    fn SecCodeCopySigningInformation(code: *const libc::c_void, flags: u32, info: *mut CFDictionaryRef) -> i32;
    static kSecCodeInfoTeamIdentifier: CFStringRef;
    static kSecCodeInfoFlags: CFStringRef;
}
const K_SEC_CS_SIGNING_INFORMATION: u32 = 1 << 1;
/// CodeDirectory flags `adhoc` and `linker-signed` (the kernel's process flags do not carry them).
const CD_ADHOC: u32 = 0x2;
const CD_LINKER_SIGNED: u32 = 0x20000;

/// `false` when the signing information cannot be read, so an unreadable signed build never falls back to a key
/// file; a readable one without Team ID that is ad-hoc, linker-signed or carries no flags (unsigned) is a dev build.
pub fn own_dev_signed() -> bool {
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::number::CFNumber;
    static DEV: OnceLock<bool> = OnceLock::new();
    *DEV.get_or_init(|| {
        let Ok(me) = SecCode::for_self(Flags::NONE) else { return false };
        let mut info: CFDictionaryRef = std::ptr::null();
        let rc = unsafe { SecCodeCopySigningInformation(me.as_CFTypeRef(), K_SEC_CS_SIGNING_INFORMATION, &mut info) };
        if rc != 0 || info.is_null() {
            return false;
        }
        let dict: CFDictionary<CFString, core_foundation::base::CFType> = unsafe { CFDictionary::wrap_under_create_rule(info) };
        if dict.find(&unsafe { CFString::wrap_under_get_rule(kSecCodeInfoTeamIdentifier) }).is_some() {
            return false;
        }
        match dict.find(&unsafe { CFString::wrap_under_get_rule(kSecCodeInfoFlags) }) {
            Some(v) => v.downcast::<CFNumber>().and_then(|n| n.to_i64()).is_some_and(|f| f as u32 & (CD_ADHOC | CD_LINKER_SIGNED) != 0),
            None => true,
        }
    })
}

/// Our own Team ID, read from our signature (nothing team-specific compiled in); `None` when
/// this binary is not signed with a Team ID (development build).
pub fn own_team() -> Option<String> {
    use core_foundation::dictionary::CFDictionary;
    static TEAM: OnceLock<Option<String>> = OnceLock::new();
    TEAM.get_or_init(|| {
        let me = SecCode::for_self(Flags::NONE).ok()?;
        let mut info: CFDictionaryRef = std::ptr::null();
        let rc = unsafe { SecCodeCopySigningInformation(me.as_CFTypeRef(), K_SEC_CS_SIGNING_INFORMATION, &mut info) };
        if rc != 0 || info.is_null() {
            return None;
        }
        let dict: CFDictionary<CFString, core_foundation::base::CFType> = unsafe { CFDictionary::wrap_under_create_rule(info) };
        let key = unsafe { CFString::wrap_under_get_rule(kSecCodeInfoTeamIdentifier) };
        dict.find(&key)?.downcast::<CFString>().map(|s| s.to_string())
    })
    .clone()
}

/// The directory for Muya's sockets: `~/Library/Application Support/Muya`, or the per-user
/// temporary directory when that path would not fit `sockaddr_un` (103 bytes) for the longest
/// socket name. Created 0700 and checked to be ours.
#[cfg(not(feature = "e2e"))]
pub fn socket_dir() -> std::io::Result<std::path::PathBuf> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let longest = "/muyad-broker.sock".len();
    let home = std::env::var_os("HOME").ok_or_else(|| std::io::Error::other("HOME not set"))?;
    let mut dir = std::path::PathBuf::from(home).join("Library/Application Support/Muya");
    if dir.as_os_str().len() + longest > 103 {
        dir = user_temp_dir()?.join("muya");
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let meta = std::fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::getuid() } {
        return Err(std::io::Error::other(format!("{} is not our directory", dir.display())));
    }
    Ok(dir)
}

/// D17: an e2e build has no default socket and no temp-dir fallback; every socket path is passed explicitly.
#[cfg(feature = "e2e")]
pub fn socket_dir() -> std::io::Result<std::path::PathBuf> {
    Err(std::io::Error::other("this test build has no default socket directory: pass --socket"))
}

/// The passwd-database home of this user (`getpwuid_r`); `None` when the lookup fails.
pub fn passwd_home() -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    let rc = unsafe { libc::getpwuid_r(libc::getuid(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if rc != 0 || out.is_null() || pw.pw_dir.is_null() {
        return None;
    }
    let dir = unsafe { std::ffi::CStr::from_ptr(pw.pw_dir) };
    (!dir.to_bytes().is_empty()).then(|| std::path::PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes())))
}

/// Why `home` must be refused (D17 guard), `None` for a redirected state root. Equality after resolving symlinks,
/// never a prefix test: the state root itself lives under the real home.
#[cfg(any(test, feature = "e2e"))]
pub fn real_home_refusal(home: Option<&std::ffi::OsStr>, passwd: Option<&std::path::Path>) -> Option<String> {
    let Some(home) = home.filter(|h| !h.is_empty()) else { return Some("HOME is not set".into()) };
    let home = std::path::Path::new(home);
    if !home.is_absolute() {
        return Some(format!("HOME {} is not absolute", home.display()));
    }
    let Some(passwd) = passwd else { return Some("the passwd home cannot be read".into()) };
    let norm = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.components().collect());
    (norm(home) == norm(passwd)).then(|| format!("HOME {} is the real home", home.display()))
}

/// D17: every e2e daemon and helper calls this before it creates or binds anything.
#[cfg(feature = "e2e")]
pub fn refuse_real_home(program: &str) {
    if let Some(why) = real_home_refusal(std::env::var_os("HOME").as_deref(), passwd_home().as_deref()) {
        eprintln!("{program}: test build refuses to run: {why}");
        std::process::exit(78);
    }
}

/// `confstr(_CS_DARWIN_USER_TEMP_DIR)`: per-user, 0700, short (/var/folders/..../T/).
#[cfg(not(feature = "e2e"))]
fn user_temp_dir() -> std::io::Result<std::path::PathBuf> {
    const CS_DARWIN_USER_TEMP_DIR: libc::c_int = 65537;
    let mut buf = vec![0u8; 1024];
    let n = unsafe { libc::confstr(CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr().cast(), buf.len()) };
    if n == 0 || n > buf.len() {
        return Err(std::io::Error::other("no per-user temp dir"));
    }
    buf.truncate(n - 1);
    Ok(std::path::PathBuf::from(String::from_utf8_lossy(&buf).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_user_peer_is_accepted_in_a_dev_build_and_session_rule_applies() {
        let (a, _b) = UnixStream::pair().unwrap();
        let peer = verify(&a, &[MUYAD_ID], None).unwrap();
        assert_eq!(peer.pid, std::process::id() as i32);
        assert_eq!(peer.trust, if own_team().is_some() { Trust::Signed } else { Trust::DevSameUser });
        // muyad's caller class reads the matched identifier: a Signed peer names it, a dev-build peer has none.
        assert_eq!(peer.identifier.as_deref(), own_team().is_some().then_some(MUYAD_ID));
        let my_sid = unsafe { libc::getsid(0) };
        let err = verify(&a, &[MUYAD_ID], Some(&[my_sid])).unwrap_err();
        assert!(err.contains("inside PTY session"), "{err}");
    }

    const PRODUCTION_IDS: [&str; 6] =
        ["com.staunch.muya", "com.staunch.muya.native", "com.staunch.muya.ptyd", "com.staunch.muya.muyad", "com.staunch.muya.mcp", "com.staunch.muya.muyactl"];

    #[test]
    fn identifiers_belong_to_exactly_one_namespace() {
        let ids = [APP_ID, APP_NATIVE_ID, PTYD_ID, MUYAD_ID, SIDECAR_ID, MUYACTL_ID];
        #[cfg(not(feature = "e2e"))]
        {
            assert_eq!(ids, PRODUCTION_IDS);
            assert!(ids.iter().all(|i| !i.contains(".e2e")), "a production id names the e2e namespace");
        }
        #[cfg(feature = "e2e")]
        {
            assert_eq!(APP_ID, "com.staunch.muya.e2e");
            assert!(ids[1..].iter().all(|i| i.starts_with("com.staunch.muya.e2e.")), "{ids:?}");
            assert!(ids.iter().all(|i| !PRODUCTION_IDS.contains(i)), "an e2e id equals a production id");
            assert!(socket_dir().is_err(), "an e2e build has no default socket directory");
        }
        let mut uniq = ids.to_vec();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), ids.len());
    }

    #[test]
    fn the_real_home_is_refused_and_a_state_root_is_not() {
        let base = std::env::temp_dir().join(format!("muya-peer-home-{}", std::process::id()));
        let real = base.join("real");
        let root = real.join("Library/Application Support/MuyaE2E/home");
        std::fs::create_dir_all(&root).unwrap();
        let link = base.join("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let refused = |h: &std::path::Path| real_home_refusal(Some(h.as_os_str()), Some(&real));
        // Negative controls: the real home in every spelling, an unset / empty / relative HOME, an unreadable passwd entry.
        assert!(refused(&real).is_some());
        assert!(refused(std::path::Path::new(&format!("{}/", real.display()))).is_some());
        assert!(refused(&real.join("Library/..")).is_some());
        assert!(refused(&link).is_some(), "a symlink to the real home is the real home");
        assert!(real_home_refusal(None, Some(&real)).is_some());
        assert!(real_home_refusal(Some(std::ffi::OsStr::new("")), Some(&real)).is_some());
        assert!(real_home_refusal(Some(std::ffi::OsStr::new("rel/home")), Some(&real)).is_some());
        assert!(real_home_refusal(Some(root.as_os_str()), None).is_some());
        // Accepted: the state root under the real home (no prefix rule) and an unrelated directory.
        assert_eq!(refused(&root), None);
        assert_eq!(refused(&base), None);
        assert!(passwd_home().is_some_and(|p| p.is_absolute()));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(not(feature = "e2e"))]
    #[test]
    fn socket_dir_is_private_and_fits_sun_path() {
        use std::os::unix::fs::PermissionsExt;
        let d = socket_dir().unwrap();
        assert!(d.as_os_str().len() + "/muyad-broker.sock".len() <= 103);
        assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(user_temp_dir().unwrap().as_os_str().len() < 80);
    }

    fn identity(valid: bool, cdhash: Option<Cdhash>) -> KernelIdentity {
        KernelIdentity { valid, cdhash, identifier: Some(PTYD_ID.into()) }
    }

    /// D25 cases (b)-(e) of AC55 on the pure decision; muyad's `handoff_link_verifies_ptyd_peer` repeats them with
    /// its compiled ledger.
    #[test]
    fn kernel_fallback_needs_valid_and_a_trusted_cdhash() {
        let released = [1u8; 20];
        let sibling = [2u8; 20];
        let other = [3u8; 20];
        assert!(fallback_accepts(&identity(true, Some(released)), &[released], None).is_ok());
        assert!(fallback_accepts(&identity(true, Some(sibling)), &[released], Some(&sibling)).is_ok());
        // Right identifier string (and any team), unknown cdhash: refused.
        assert!(fallback_accepts(&identity(true, Some(other)), &[released], Some(&sibling)).is_err());
        assert!(fallback_accepts(&identity(false, Some(released)), &[released], Some(&released)).is_err());
        assert!(fallback_accepts(&identity(true, None), &[released], None).is_err());
    }

    /// The kernel and the static reading agree on the cdhash of this test binary (linker ad-hoc signature).
    #[test]
    fn kernel_and_static_cdhash_agree_for_this_process() {
        let (a, _b) = UnixStream::pair().unwrap();
        let token = audit_token(&a).unwrap();
        let k = kernel_identity(&token);
        assert!(k.valid, "{k:?}");
        let mine = own_cdhash().expect("arm64 binaries always carry a signature");
        assert_eq!(k.cdhash, Some(mine));
        let exe = std::env::current_exe().unwrap();
        assert_eq!(static_cdhash(&exe, "any", None).unwrap(), mine);
        assert!(!file_gone(std::process::id() as i32));
        // A process that does not exist is not "file gone" (proc_pidpath answers ESRCH, not ENOENT).
        if unsafe { libc::kill(999_999, 0) } != 0 {
            assert!(!file_gone(999_999));
        }
    }

    /// `file_gone` turns true once the running file is deleted; the kernel still reports the cdhash.
    /// Muya's programs have one slice. macOS 27 ships its own with a third one that the kernel does not pick here, but
    /// that a look at the file takes for the native one.
    fn one_slice(from: &str, to: &std::path::Path) {
        assert!(std::process::Command::new("/usr/bin/lipo").args([from, "-thin", "arm64e", "-output"]).arg(to).status().unwrap().success());
    }

    #[test]
    fn file_gone_after_unlink_and_kernel_still_knows_the_cdhash() {
        let dir = std::env::temp_dir().join(format!("muya-peer-gone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let copy = dir.join("sleeper");
        one_slice("/bin/sleep", &copy);
        let st = std::process::Command::new("/usr/bin/codesign").args(["-f", "-s", "-"]).arg(&copy).output().unwrap();
        assert!(st.status.success(), "{st:?}");
        let expect = static_cdhash(&copy, "x", None).unwrap();
        let mut child = std::process::Command::new(&copy).arg("20").spawn().unwrap();
        let pid = child.id() as i32;
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!file_gone(pid));
        std::fs::remove_file(&copy).unwrap();
        assert!(file_gone(pid));
        let mut hash = [0u8; 20];
        assert_eq!(unsafe { csops(pid, CS_OPS_CDHASH, hash.as_mut_ptr().cast(), 20) }, 0);
        assert_eq!(hash, expect);
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real fallback path short of the Team ID gate: facts read through a live peer's audit token after its file
    /// is deleted; only a matching sibling cdhash admits it, and the same peer with its file present is refused.
    #[test]
    fn fallback_reads_real_facts_from_a_gone_file_peer() {
        let dir = std::env::temp_dir().join(format!("mpf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (copy, sock) = (dir.join("nc"), dir.join("s"));
        one_slice("/usr/bin/nc", &copy);
        assert!(std::process::Command::new("/usr/bin/codesign").args(["-f", "-s", "-"]).arg(&copy).output().unwrap().status.success());
        let expect = static_cdhash(&copy, "x", None).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let mut child = std::process::Command::new(&copy).arg("-U").arg(&sock).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
        let (stream, _) = listener.accept().unwrap();
        let decide = |sibling: Option<&Cdhash>| compose_fallback(Err("primary".into()), true, || read_facts(&stream, Instant::now()), &[], sibling);
        assert!(decide(Some(&expect)).is_err(), "file present: refused");
        std::fs::remove_file(&copy).unwrap();
        let facts = read_facts(&stream, Instant::now()).unwrap();
        assert!(facts.same_uid && facts.file_gone && facts.kernel.valid, "{facts:?}");
        assert_eq!((facts.kernel.cdhash, facts.peer.pid), (Some(expect), child.id() as i32));
        let peer = decide(Some(&expect)).unwrap();
        assert_eq!((peer.pid, peer.trust), (child.id() as i32, Trust::KernelCdhash));
        assert!(decide(Some(&[0x42; 20])).is_err() && decide(None).is_err(), "an untrusted cdhash is refused");
        assert!(compose_fallback(Err("primary".into()), false, || read_facts(&stream, Instant::now()), &[], Some(&expect)).is_err(), "unanchored");
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

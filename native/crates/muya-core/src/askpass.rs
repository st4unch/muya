//! Deterministic SSH/SCP password injection via `SSH_ASKPASS` (replaces the racy
//! PTY-prompt-matching in `pty::run_with_injection` for the broker's ssh_run/ssh_scp).
//!
//! WHY (operator-confirmed against a real CyberArk PSMP, 2026-08-05): PTY-prompt
//! matching races the chunked "Vault Password:" keyboard-interactive challenge —
//! scp missed it (timeout) or caught it wrong (exit 255); ssh_run hit it ~1/3.
//! `SSH_ASKPASS` + `SSH_ASKPASS_REQUIRE=force` (OpenSSH 8.4+; macOS ships 9/10) makes
//! ssh/scp fetch the password from a helper — no prompt timing, no PTY, no race.
//!
//! SECRET HANDOFF: the helper is a relay. It sends the prompt over a private Unix socket and prints what comes
//! back. Everything is decided here, per connection:
//!  - WHO: the peer must be the helper's `nc`, running under the very ssh/scp this run started. The kernel names
//!    the peer, so knowing the socket's path (or reading the whole directory) gets a process nothing.
//!  - WHAT: only a prompt that asks for the account's password is answered (`classify`).
//!  - WHOSE: only the ssh that logs in to the target itself, never a jump host's: the password belongs to the target.
//!  - HOW OFTEN: once per run, so a stale password costs one failed login, not several.
//! The secret is NEVER in the child's argv, env, `ps`/proc, logs, or on disk.
//!
//! AC6 PRESERVED: a PSMP 2FA/OTP/passcode challenge never gets the password (account-lockout protection). Refusing
//! is not enough there: ssh would send an empty answer, itself a failed attempt, so the run is ended instead.
//!
//! NOT COVERED: a process of the same user outside any sandbox can still replace the helper script before ssh starts
//! it, change `~/.ssh/config`, or ask Muya's own broker socket. The ssh of a jump host gets nothing, but a ProxyCommand
//! the operator chose runs under our ssh, and one written to imitate the helper could still pass for it.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use crate::broker::{ancestors_via, parent_of};
use crate::inject::{CommandOutput, PromptStop, CAPTURE_CAP};
use crate::inventory::tools::exited_nowait;
use crate::schedules::kill_group;

/// Where a run's private directory lives, and what its name starts with. Fixed and short: a socket path may have
/// 103 bytes, which a long TMPDIR would exceed. The agents' sandbox denies exactly this prefix.
const BASE: &str = "/private/tmp";
const NAME: &str = "muya-askpass-";
const NC: &str = "/usr/bin/nc";
/// How long output may still arrive once ssh is gone, before whoever holds the pipes is no longer waited for.
const DRAIN: Duration = Duration::from_secs(1);
const MAX_PROMPT: usize = 16 * 1024;

/// The askpass helper. `$1` = the prompt ssh/scp is asking for, `$PPID` = the ssh that asks. An empty answer is a refusal.
const HELPER_SCRIPT: &str = r#"#!/bin/sh
a=$(printf '%s\n%s\0' "$PPID" "$1" | /usr/bin/nc -U "$MUYA_ASKPASS_SOCK")
[ -n "$a" ] || exit 1
printf '%s' "$a"
"#;

/// What the path of every run's private directory starts with.
pub fn dir_prefix() -> PathBuf {
    PathBuf::from(BASE).join(NAME)
}

struct Askpass {
    _dir: tempfile::TempDir,
    script: PathBuf,
    sock: PathBuf,
    listener: UnixListener,
}

fn setup_askpass() -> Result<Askpass, String> {
    let dir = tempfile::Builder::new()
        .prefix(NAME)
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(BASE)
        .map_err(|e| format!("askpass tempdir: {e}"))?;
    let sock = dir.path().join("s");
    let listener = UnixListener::bind(&sock).map_err(|e| format!("askpass socket: {e}"))?;
    listener.set_nonblocking(true).map_err(|e| format!("askpass socket: {e}"))?;
    let script = dir.path().join("askpass");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&script)
        .and_then(|mut f| f.write_all(HELPER_SCRIPT.as_bytes()))
        .map_err(|e| format!("askpass script: {e}"))?;
    Ok(Askpass { _dir: dir, script, sock, listener })
}

/// What a prompt asks for.
#[derive(Debug, PartialEq, Eq)]
enum Ask {
    /// The account's password: the only one that is answered.
    Password,
    /// A one-time code on a PSMP connection.
    Challenge,
    /// Whether to trust a host key.
    HostKey,
    /// The passphrase of a key on this Mac. ssh uses the answer here and sends it to nobody.
    Passphrase,
    /// Something else ssh asks for itself (a PIN): refusing it sends nothing to the server.
    Local,
    /// A question of the server that the password does not answer.
    Unknown,
}

/// Fails closed: anything that does not END in a request for the current password is refused. ssh puts `(user@host) ` in
/// front of a server's own prompt, so only what follows is judged: a user or host named `otp` cannot change the result,
/// and a server cannot pass its question off as ssh's own.
fn classify(prompt: &str, is_psmp: bool) -> Ask {
    let p = prompt.trim().to_lowercase();
    if p.starts_with("the authenticity of host") || p.starts_with("please type 'yes'") {
        return Ask::HostKey;
    }
    let asked = p.strip_prefix('(').and_then(|r| r.split_once(") ")).filter(|(who, _)| who.contains('@')).map(|(_, t)| t);
    let t = asked.unwrap_or(&p);
    if (asked.is_none() && p.ends_with("'s password:")) || password_for_login(t) {
        return Ask::Password;
    }
    let one_time = ["one-time", "one time", "otp", "verification code"].iter().any(|w| t.contains(w));
    if is_psmp && (one_time || t.contains("passcode")) {
        return Ask::Challenge;
    }
    let replaces = ["new password:", "confirm password:", "repeat password:"].iter().any(|w| t.ends_with(w));
    // `passcode:` on a direct connection: RADIUS servers name the ordinary password so (AC4).
    if !one_time && !replaces && (t.ends_with("password:") || t.ends_with("passcode:")) {
        return Ask::Password;
    }
    if asked.is_none() && p.starts_with("enter passphrase for key '") && p.ends_with("':") {
        return Ask::Passphrase;
    }
    if asked.is_none() && !replaces {
        return Ask::Local;
    }
    Ask::Unknown
}

/// `password for user@host:`, as some servers (FreeBSD, Kerberos) ask; nothing else may stand in between.
fn password_for_login(t: &str) -> bool {
    let login = t.strip_prefix("password for ").and_then(|r| r.strip_suffix(':'));
    login.is_some_and(|l| l.contains('@') && !l.contains(char::is_whitespace))
}

/// One line of plain text for a log or a message: no control characters, at most 300.
fn plain(text: &str) -> String {
    text.chars().map(|c| if c == '\n' { ' ' } else { c }).filter(|c| !c.is_control()).take(300).collect()
}

extern "C" {
    /// libproc: the path of the process an audit token names; fails once that process has ended or become another program.
    fn proc_pidpath_audittoken(token: *const [u32; 8], buffer: *mut libc::c_void, size: u32) -> libc::c_int;
}

/// Who the peer is, when it is our helper's `nc`: its audit token, and the processes between it and `root` (nearest
/// first, `root` last). The kernel names the process that used the other end LAST, looked up at the time of the call.
fn helper_under(conn: &UnixStream, root: i32) -> Option<([u32; 8], Vec<i32>)> {
    let mut token = [0u32; 8];
    let mut len = std::mem::size_of_val(&token) as libc::socklen_t;
    // SAFETY: `token` has the size of the audit_token_t the kernel fills in.
    let rc = unsafe { libc::getsockopt(conn.as_raw_fd(), libc::SOL_LOCAL, libc::LOCAL_PEERTOKEN, token.as_mut_ptr().cast(), &mut len) };
    if rc != 0 {
        return None;
    }
    let peer = token[5] as i32;
    let mut line = ancestors_via(peer, parent_of);
    // Twice the same: every parent was alive throughout, so no link of the chain is a reused pid.
    if ancestors_via(peer, parent_of) != line {
        return None;
    }
    let end = line.iter().position(|p| *p == root)?;
    line.truncate(end + 1);
    line.remove(0);
    // Asked last: the token still names a living process, so the chain above was walked from that very process.
    let mut path = [0u8; 4096];
    // SAFETY: the buffer is writable for the length passed.
    let n = unsafe { proc_pidpath_audittoken(&token, path.as_mut_ptr().cast(), path.len() as u32) };
    (n > 0 && &path[..n as usize] == NC.as_bytes() && !line.is_empty()).then_some((token, line))
}

/// `<pid of the asking ssh>\n<prompt>\0`
fn read_prompt(conn: &mut UnixStream) -> Option<(i32, String)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while buf.last() != Some(&0) {
        match conn.read(&mut chunk) {
            Ok(n) if n > 0 && buf.len() < MAX_PROMPT => buf.extend_from_slice(&chunk[..n]),
            _ => return None,
        }
    }
    buf.pop();
    let text = String::from_utf8_lossy(&buf);
    let (pid, prompt) = text.split_once('\n')?;
    Some((pid.parse().ok()?, prompt.to_string()))
}

/// Answers the helper for one run, and remembers what was asked.
struct Answers {
    secret: Zeroizing<String>,
    is_psmp: bool,
    root: i32,
    /// How far below `root` the ssh is that logs in to the target: 0 for ssh itself, 1 for the one scp starts.
    depth: usize,
    prompts: Vec<String>,
    /// The password was given out.
    served: bool,
    /// The keys whose passphrase was answered: a second question means that it was wrong, and ssh then goes on without the key.
    keys: Vec<String>,
    challenge: bool,
    stop: Option<PromptStop>,
}

impl Answers {
    /// False = end the run now. Dropping the connection without an answer is a refusal.
    fn serve(&mut self, mut conn: UnixStream) -> bool {
        // An accepted socket inherits O_NONBLOCK from its listener here.
        let limit = Some(Duration::from_secs(5));
        if conn.set_nonblocking(false).and(conn.set_read_timeout(limit)).and(conn.set_write_timeout(limit)).is_err() {
            return true;
        }
        let Some(peer) = helper_under(&conn, self.root) else {
            crate::debuglog::log("[askpass] refused a connection that is not from this run's helper");
            return true;
        };
        let line = &peer.1;
        let Some((asker, prompt)) = read_prompt(&mut conn).filter(|(asker, _)| line.contains(asker)) else {
            return true;
        };
        // Now the last to use the other end is whoever wrote this prompt: it must still be the same `nc`.
        if helper_under(&conn, self.root).as_ref() != Some(&peer) {
            return true;
        }
        self.prompts.push(plain(&prompt));
        match classify(&prompt, self.is_psmp) {
            Ask::Password | Ask::Challenge | Ask::Unknown if line.iter().rev().nth(self.depth) != Some(&asker) => {
                self.stop = Some(PromptStop::JumpHost)
            }
            Ask::Password if self.served => self.stop = Some(PromptStop::AskedAgain),
            Ask::Password => {
                self.served = true;
                let _ = conn.write_all(self.secret.as_bytes());
                return true;
            }
            Ask::Challenge => self.challenge = true,
            Ask::Unknown => self.stop = Some(PromptStop::Question(plain(&prompt))),
            Ask::HostKey => {
                // ssh gives up by itself here, with its own message and nothing sent to the server.
                let key = prompt.lines().find(|l| l.contains("fingerprint is")).map(plain);
                self.stop.get_or_insert(PromptStop::HostKey(key));
                return true;
            }
            // Only to the ssh that logs in to the target: any other program that asks could keep the answer.
            Ask::Passphrase if line.iter().rev().nth(self.depth) == Some(&asker) && !self.keys.contains(&prompt) => {
                let _ = conn.write_all(self.secret.as_bytes());
                self.keys.push(prompt);
                return true;
            }
            Ask::Passphrase | Ask::Local => return true,
        }
        // Before the connection closes: an empty answer to the server would be one more failed login.
        kill_group(self.root, libc::SIGKILL);
        false
    }
}

/// One output pipe of the child, read without ever blocking.
struct Capture<R> {
    src: Option<R>,
    buf: Vec<u8>,
}

impl<R: Read + AsRawFd> Capture<R> {
    fn new(src: Option<R>) -> Self {
        if let Some(fd) = src.as_ref().map(|s| s.as_raw_fd()) {
            // SAFETY: plain fcntl on our own end of the pipe.
            unsafe { libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK) };
        }
        Capture { src, buf: Vec::new() }
    }

    /// For poll(2), which skips a negative descriptor.
    fn fd(&self) -> RawFd {
        self.src.as_ref().map_or(-1, |s| s.as_raw_fd())
    }

    /// Takes what is there. Past the cap it is still read, so the child does not block on a full pipe.
    fn pump(&mut self) {
        let mut chunk = [0u8; 8192];
        // Bounded, so an endless writer cannot keep the deadline from being checked.
        for _ in 0..64 {
            let Some(src) = self.src.as_mut() else { return };
            match src.read(&mut chunk) {
                Ok(n) if n > 0 => {
                    let room = CAPTURE_CAP.saturating_sub(self.buf.len());
                    self.buf.extend_from_slice(&chunk[..n.min(room)]);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                _ => self.src = None,
            }
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.buf).into_owned()
    }
}

/// Sleeps until one of `fds` has something, at most `max`.
fn wait_any(fds: &[RawFd], max: Duration) {
    let mut set: Vec<libc::pollfd> = fds.iter().map(|&fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }).collect();
    // SAFETY: `set` is a valid array of that length for the duration of the call.
    unsafe { libc::poll(set.as_mut_ptr(), set.len() as libc::nfds_t, max.as_millis() as libc::c_int) };
}

/// ssh keeps the FIRST value of an option, so this leading `-o` beats the server's own options and ssh_config.
fn askpass_args(args: &[String], armed: bool) -> Vec<String> {
    let cap = ["-o", "NumberOfPasswordPrompts=1"];
    cap.iter().filter(|_| armed).map(|s| s.to_string()).chain(args.iter().cloned()).collect()
}

/// Run `program args`, answering the SSH password prompt deterministically via
/// SSH_ASKPASS when `secret` is `Some`. Mirrors `pty::run_with_injection`'s
/// `CommandOutput` contract. `secret = None` runs the command plainly. No PTY, no race.
pub fn run_with_askpass(
    program: &str,
    args: &[String],
    secret: Option<Zeroizing<String>>,
    timeout: Duration,
    is_psmp: bool,
) -> Result<CommandOutput, String> {
    run_with_askpass_labeled(program, args, secret, timeout, is_psmp, "")
}

/// `run_with_askpass`, ending with one `[askpass <label>]` debug-log line: every prompt ssh asked (its text,
/// never the answer), whether a challenge was withheld, exit, timeout, duration and how much it wrote, never what.
pub fn run_with_askpass_labeled(
    program: &str,
    args: &[String],
    secret: Option<Zeroizing<String>>,
    timeout: Duration,
    is_psmp: bool,
    label: &str,
) -> Result<CommandOutput, String> {
    let t0 = Instant::now();
    let ap = match secret {
        Some(_) => Some(setup_askpass()?),
        None => None,
    };

    let mut cmd = Command::new(program);
    cmd.args(askpass_args(args, ap.is_some()))
        .env("TERM", "xterm-256color")
        // No controlling TTY: askpass is used precisely so no PTY/prompt is needed.
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        // Capture stderr so a failed ssh/scp surfaces its REAL error (auth/PSMP DLP/
        // protocol message) instead of a bare exit code. Never holds the password.
        .stderr(Stdio::piped())
        // scp's own ssh, a ProxyCommand and the helper end together with the child.
        .process_group(0);
    if let Some(ap) = &ap {
        cmd.env("SSH_ASKPASS", &ap.script)
            .env("SSH_ASKPASS_REQUIRE", "force")
            // Some OpenSSH builds still gate askpass on DISPLAY even with
            // REQUIRE=force; a dummy value is harmless and covers that.
            .env("DISPLAY", ":0")
            .env("MUYA_ASKPASS_SOCK", &ap.sock);
    }
    for (k, _) in std::env::vars() {
        if k.starts_with("CLAUDE") || k == "AI_AGENT" {
            cmd.env_remove(&k);
        }
    }

    let mut child = cmd.spawn().map_err(|e| format!("spawn {program}: {e}"))?;
    let pid = child.id() as i32;
    let mut answers = secret.map(|secret| Answers {
        secret,
        is_psmp,
        root: pid,
        depth: usize::from(Path::new(program).file_name().is_some_and(|n| n == "scp")),
        prompts: Vec::new(),
        served: false,
        keys: Vec::new(),
        challenge: false,
        stop: None,
    });
    let mut out = Capture::new(child.stdout.take());
    let mut err = Capture::new(child.stderr.take());
    let listener = ap.as_ref().map(|a| &a.listener);
    let listener_fd = listener.map_or(-1, |l| l.as_raw_fd());

    // One thread and no joins: the deadline holds whatever the child's descendants do with the pipes. The exit is
    // observed without reaping, so the pid (and its group) cannot be reused before the kill below.
    let deadline = t0 + timeout;
    let (mut timed_out, mut ended) = (false, false);
    while !ended {
        wait_any(&[out.fd(), err.fd(), listener_fd], Duration::from_millis(50));
        out.pump();
        err.pump();
        if exited_nowait(pid) {
            break;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            break;
        }
        if let (Some(l), Some(a)) = (listener, answers.as_mut()) {
            if let Ok((conn, _)) = l.accept() {
                ended = !a.serve(conn);
            }
        }
    }
    if timed_out || ended {
        kill_group(pid, libc::SIGKILL);
    }
    let drained = Instant::now() + DRAIN;
    while (out.src.is_some() || err.src.is_some()) && Instant::now() < drained {
        wait_any(&[out.fd(), err.fd()], Duration::from_millis(50));
        out.pump();
        err.pump();
    }
    // After an ordinary exit the group is left alone unless it still holds our pipes: the ProxyCommand of a
    // connection that ControlPersist keeps for the next call lives in it.
    if out.src.is_some() || err.src.is_some() {
        kill_group(pid, libc::SIGKILL);
    }
    let status = child.wait().map_err(|e| format!("wait {program}: {e}"))?;
    let exit_code = match (timed_out, ended) {
        (true, _) => None,
        // What ssh itself returns for a login that failed.
        (_, true) => Some(255),
        _ => status.code(),
    };

    let challenge_detected = answers.as_ref().is_some_and(|a| a.challenge);
    let injected = answers.as_ref().is_some_and(|a| a.served) && !challenge_detected;
    let (prompts, stopped) = answers.map(|a| (a.prompts, a.stop)).unwrap_or_default();
    let (stdout, stderr) = (out.text(), err.text());

    if crate::debuglog::enabled() {
        crate::debuglog::log(&format!(
            "[askpass {label}] {} prompt(s) {prompts:?} challenge_withheld={challenge_detected} stopped={stopped:?} \
             exit={exit_code:?} timedOut={timed_out} in {}ms stdout={}B stderr={}B",
            prompts.len(),
            t0.elapsed().as_millis(),
            stdout.len(),
            stderr.len()
        ));
    }

    // `ap` (the TempDir, incl. the socket) is unlinked here on Drop.
    Ok(CommandOutput { stdout, exit_code, timed_out, challenge_detected, injected, stopped, stderr })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server's own prompt as ssh shows it.
    fn from_server(text: &str) -> String {
        format!("(ops@srv.example) {text}")
    }

    #[test]
    fn only_a_request_for_the_current_password_is_answered() {
        for psmp in [false, true] {
            for p in ["Vault Password:", "Password: ", "(current) UNIX password: "] {
                assert_eq!(classify(p, psmp), Ask::Password, "psmp={psmp} {p:?}");
                assert_eq!(classify(&from_server(p), psmp), Ask::Password, "psmp={psmp} {p:?}");
            }
            // Words of the login or the host do not count.
            for p in ["(otp@reason.example) Password: ", "otp@passcode.example's password: "] {
                assert_eq!(classify(p, psmp), Ask::Password, "psmp={psmp} {p:?}");
            }
            for p in [
                "Please enter the reason for password access:",
                "Ticket ID:",
                "Username:",
                "New password: ",
                "Retype new password: ",
                "Password change is due. Continue? (yes/no)",
                // A server cannot pass its own question off as ssh's.
                "The authenticity of host 'x' can't be established.",
            ] {
                assert_eq!(classify(&from_server(p), psmp), Ask::Unknown, "psmp={psmp} {p:?}");
            }
            assert_eq!(classify(&from_server("Password for ops@srv.example:"), psmp), Ask::Password);
            for p in ["Password for the new token:", "New password for ops@srv.example:", "Password for ops@srv.example (new):"] {
                assert_eq!(classify(&from_server(p), psmp), Ask::Unknown, "psmp={psmp} {p:?}");
            }
            assert_ne!(classify(&from_server("One-time password for ops@srv.example:"), psmp), Ask::Password);
            assert_eq!(classify("Enter ops@srv.example's new password: ", psmp), Ask::Unknown);
            assert_eq!(classify("Enter passphrase for key '/keys/id_ed25519': ", psmp), Ask::Passphrase);
            assert_eq!(classify(&from_server("Enter passphrase for key '/keys/id_ed25519': "), psmp), Ask::Unknown, "a server cannot ask for it");
            for p in ["Enter PIN for ED25519-SK key /keys/sk: ", "Accept updated hostkeys? (yes/no): ", ""] {
                assert_eq!(classify(p, psmp), Ask::Local, "psmp={psmp} {p:?}");
            }
            for p in [
                "The authenticity of host 'password:' can't be established.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ",
                "Please type 'yes', 'no' or the fingerprint: ",
            ] {
                assert_eq!(classify(p, psmp), Ask::HostKey, "psmp={psmp} {p:?}");
            }
        }
    }

    #[test]
    fn a_one_time_code_never_gets_the_password_and_is_a_challenge_on_psmp() {
        for p in ["One-time code:", "OTP:", "One-time password: ", "Verification code: "] {
            for p in [p.to_string(), from_server(p)] {
                assert_eq!(classify(&p, true), Ask::Challenge, "{p}");
                assert_ne!(classify(&p, false), Ask::Password, "{p}");
            }
        }
        // AC4: a direct `passcode:` is the ordinary password.
        assert_eq!(classify("Enter your passcode:", true), Ask::Challenge);
        assert_eq!(classify("Enter your passcode:", false), Ask::Password);
    }

    #[test]
    fn the_prompt_cap_leads_the_arguments_only_when_armed() {
        let base = vec!["-p".to_string(), "22".to_string(), "host".to_string()];
        assert_eq!(askpass_args(&base, true), ["-o", "NumberOfPasswordPrompts=1", "-p", "22", "host"]);
        assert_eq!(askpass_args(&base, false), base);
    }

    // LIVE determinism (Docker `muya-ssh-test`, testuser/Sup3rSecret!@127.0.0.1:2222).
    //   cargo test --lib askpass_ssh_run_live -- --ignored --nocapture
    #[test]
    #[ignore = "needs the muya-ssh-test docker container"]
    fn askpass_ssh_run_live() {
        let args: Vec<String> = [
            "-o",
            "PubkeyAuthentication=no",
            "-o",
            "StrictHostKeyChecking=no",
            "-o",
            "UserKnownHostsFile=/dev/null",
            "-o",
            "LogLevel=ERROR",
            "-p",
            "2222",
            "testuser@127.0.0.1",
            "echo MUYA_ASKPASS_OK",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        for i in 0..15 {
            let out = run_with_askpass(
                "ssh",
                &args,
                Some(Zeroizing::new("Sup3rSecret!".to_string())),
                Duration::from_secs(30),
                false,
            )
            .unwrap();
            assert_eq!(out.exit_code, Some(0), "run {i}: exit {:?}", out.exit_code);
            assert!(!out.timed_out, "run {i}: timed out");
            assert!(out.injected, "run {i}: helper not called");
            assert!(
                out.stdout.contains("MUYA_ASKPASS_OK"),
                "run {i}: stdout={:?}",
                out.stdout
            );
        }
        println!("askpass_ssh_run_live: 15/15 deterministic auth via SSH_ASKPASS");
    }

    #[test]
    fn the_log_line_tells_how_much_ssh_wrote_to_stderr_not_what() {
        let _g = crate::debuglog::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dbg.log");
        crate::debuglog::set(true, path.to_str().unwrap());
        let args = ["-c".to_string(), "echo SAID-$((6*7)) >&2; exit 3".to_string()];
        let got = run_with_askpass_labeled("/bin/sh", &args, None, Duration::from_secs(10), false, "srv_stderr").unwrap();
        crate::debuglog::set(false, path.to_str().unwrap());
        assert_eq!(got.stderr.trim(), "SAID-42", "the caller still gets it");
        let log = std::fs::read_to_string(&path).unwrap();
        let line = log.lines().find(|l| l.contains("[askpass srv_stderr]")).unwrap();
        assert!(line.ends_with("stderr=8B") && !log.contains("SAID-42"), "{line}");
    }
}

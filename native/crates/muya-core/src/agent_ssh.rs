//! Persistent, headless agent-owned SSH sessions (PRD `ssh-session`, Faz 2).
//!
//! ControlMaster multiplexing is rejected by CyberArk PSMP (L41), so "one connection,
//! many commands" cannot be done by reusing channels. Instead we keep ONE interactive
//! SSH session (one PTY, one PSMP audited session → ONE OTP/push) alive and run many
//! commands INSIDE it, framing each with a nonce'd begin/end sentinel so we can read its
//! output + exit code back. Shell state (cd/env/sudo) is preserved between commands.
//!
//! The session is headless (no visible tab): the broker owns it end to end. The password
//! is injected into the PTY exactly like `pty::run_with_injection` and never crosses to
//! the agent. A typed 2FA/OTP challenge is withheld (session can't proceed
//! non-interactively); a RADIUS push is out-of-band (the human approves once, at open).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use zeroize::Zeroizing;

const BUFFER_CAP: usize = 512 * 1024;
/// Auth (incl. a RADIUS push the human must approve) can take a while.
const READY_TIMEOUT: Duration = Duration::from_secs(90);
const DEFAULT_EXEC_TIMEOUT: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(60);

struct Session {
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    buffer: Arc<Mutex<String>>,
    child: Box<dyn Child + Send + Sync>,
    _master: Box<dyn MasterPty + Send>,
    /// Updated at the start of every `exec`. The idle reaper closes a session that
    /// hasn't been used in `IDLE_TIMEOUT` — an agent that opens a session and then
    /// forgets to `close` it (crashes, context reset) would otherwise leak the PTY
    /// process and its PSMP-audited connection for the life of the app.
    last_used: Mutex<Instant>,
}

/// A session idle this long is closed by the background reaper (see `reap_idle` /
/// `lib.rs`'s periodic sweep). Generous — a real back-and-forth shouldn't trip it —
/// but bounded, so a forgotten session doesn't run forever.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Cloneable (Arc inside) so a broker handler can move a handle into `spawn_blocking`
/// for the blocking open/exec while the session map stays shared.
#[derive(Default, Clone)]
pub struct AgentSshStore(Arc<Mutex<HashMap<String, Session>>>);

pub struct ExecOutput {
    pub stdout: String,
    pub exit_code: i32,
    pub timed_out: bool,
}

fn nonce() -> String {
    format!(
        "{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    )
}

/// Extract the output framed between `__MUYA<nonce>B__` and `__MUYA<nonce>E:<rc>__` in
/// `text`, returning `(output, exit_code)`. Pure/testable. The full markers are assembled
/// on the remote from a shell variable (`printf '%sB__' "$M"`), so the command the PTY
/// echoes back never contains a full marker — `find` only ever hits the real output.
fn extract_framed(text: &str, nonce: &str) -> Option<(String, i32)> {
    let begin = format!("__MUYA{nonce}B__");
    let end_prefix = format!("__MUYA{nonce}E:");
    let b = text.find(&begin)? + begin.len();
    let after = &text[b..];
    let e = after.find(&end_prefix)?;
    let out = &after[..e];
    let rest = &after[e + end_prefix.len()..];
    let rc = rest
        .split("__")
        .next()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(-1);
    // Trim the framing newlines the printf added around the markers.
    Some((out.trim_matches(['\r', '\n']).to_string(), rc))
}

/// Per-session trace into the Settings debug log (`[ssh-session <label>] +<ms> …`); free while it is off.
#[derive(Clone)]
struct Trace {
    label: String,
    t0: Instant,
    /// Set at shell-ready: from then on the screen is the operator's work, not the login, and is not logged.
    ready: Arc<AtomicBool>,
}

impl Trace {
    fn log(&self, msg: impl FnOnce() -> String) {
        if crate::debuglog::enabled() {
            crate::debuglog::log(&format!("[ssh-session {}] +{}ms {}", self.label, self.t0.elapsed().as_millis(), msg()));
        }
    }
}

thread_local! {
    /// The label `open_labeled` gives the next `open_with` on this thread (the server alias).
    static OPEN_LABEL: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// One line, escaped, capped and with the stored password masked: terminal output fit for the log.
fn printable(s: &str, secret: Option<&str>, max: usize) -> String {
    let masked = match secret.filter(|x| !x.is_empty()) {
        Some(sec) => s.replace(sec, "[redacted]"),
        None => s.to_string(),
    };
    let shown: String = masked.chars().take(max).collect();
    let more = if masked.chars().count() > max { "…" } else { "" };
    format!("{shown:?}{more}")
}

/// Pre-login output logged per session; enough for every banner and prompt, bounded for a chatty login.
const TRACE_OUTPUT_BUDGET: usize = 32 * 1024;

fn spawn_reader(
    mut reader: Box<dyn Read + Send>,
    buffer: Arc<Mutex<String>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    secret: Option<Zeroizing<String>>,
    is_psmp: bool,
    injected: Arc<AtomicBool>,
    challenge: Arc<AtomicBool>,
    trace: Trace,
) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        let mut done_inject = false;
        let mut tail = String::new();
        let mut traced = 0usize;
        let sec_str = secret.as_ref().map(|s| s.to_string());
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let chunk = String::from_utf8_lossy(&buf[..n]);
                    if traced < TRACE_OUTPUT_BUDGET && !trace.ready.load(Ordering::Relaxed) {
                        traced += n;
                        trace.log(|| format!("out {n}B {}", printable(&chunk, sec_str.as_deref(), 600)));
                    }
                    // Password injection (same policy as pty::run_with_injection): a PSMP
                    // typed-challenge is withheld; an ordinary password prompt is answered.
                    if let (false, Some(sec)) = (done_inject, secret.as_ref()) {
                        tail.push_str(&chunk);
                        crate::inject::trim_prompt_tail(&mut tail, 512);
                        if is_psmp && crate::inject::looks_like_challenge_prompt(&tail) {
                            done_inject = true;
                            challenge.store(true, Ordering::Relaxed);
                            trace.log(|| format!("challenge prompt, password withheld: {}", printable(&tail_end(&tail), None, 120)));
                        } else if crate::inject::looks_like_password_prompt(&tail) {
                            trace.log(|| format!("password prompt, sending the stored password: {}", printable(&tail_end(&tail), None, 120)));
                            if let Ok(mut w) = writer.lock() {
                                let _ = w.write_all(sec.as_bytes());
                                let _ = w.write_all(b"\n");
                                let _ = w.flush();
                            }
                            done_inject = true;
                            injected.store(true, Ordering::Relaxed);
                        }
                    }
                    // Poison-tolerant: a panic elsewhere must not wedge every later exec.
                    let mut b = buffer.lock().unwrap_or_else(|e| e.into_inner());
                    b.push_str(&chunk);
                    crate::inject::trim_prompt_tail(&mut b, BUFFER_CAP);
                    drop(b);
                }
                Err(e) => {
                    trace.log(|| format!("reader stopped: {e}"));
                    break;
                }
            }
        }
        trace.log(|| "ssh output closed".to_string());
    });
}

/// The last line of `s`, for naming the prompt in a log line.
fn tail_end(s: &str) -> String {
    let t = s.trim_end();
    t.rsplit(['\n', '\r']).next().unwrap_or(t).to_string()
}

/// `open`, with every step of the login written to the debug log under `label` (the server alias).
pub fn open_labeled(
    store: &AgentSshStore,
    program: &str,
    args: &[String],
    secret: Option<Zeroizing<String>>,
    is_psmp: bool,
    label: &str,
) -> Result<String, String> {
    OPEN_LABEL.with(|l| *l.borrow_mut() = label.to_string());
    let r = open(store, program, args, secret, is_psmp);
    OPEN_LABEL.with(|l| l.borrow_mut().clear());
    r
}

/// Open a persistent session: spawn the ssh PTY, inject the password on prompt, and wait
/// until the shell is interactive (a ready-probe echoes back). Returns the session id.
pub fn open(
    store: &AgentSshStore,
    program: &str,
    args: &[String],
    secret: Option<Zeroizing<String>>,
    is_psmp: bool,
) -> Result<String, String> {
    open_with(store, program, args, secret, is_psmp, READY_TIMEOUT)
}

/// How long the output must stay quiet before a login that never asked for the password (key auth, a reused ControlMaster)
/// is treated as "no prompt is coming" and the shell-ready probe may be sent.
const QUIET_BEFORE_PROBE: Duration = Duration::from_millis(2500);

/// May the shell-ready probe be written now? The password path is unchanged: with a secret armed, the probe waits until it was
/// injected. The ADDITION: a login that produced output, is not at a password / challenge prompt and has been quiet for
/// `QUIET_BEFORE_PROBE` is already past authentication (key login, multiplexed connection), so the probe may go. Nothing the
/// probe does can send the password: injection only ever happens on a seen prompt (see `spawn_reader`).
fn may_probe(need_inject: bool, injected: bool, tail: &str, quiet_for: Duration) -> bool {
    if !need_inject {
        return true;
    }
    // After the injection too: a probe typed at a prompt is an answer to it, and at a password prompt a failed login.
    // The quiet wait keeps it out of the gap before a prompt that is still on its way.
    if injected {
        return quiet_for >= QUIET_BEFORE_PROBE && !at_input_prompt(tail);
    }
    !tail.is_empty() && quiet_for >= QUIET_BEFORE_PROBE && !at_input_prompt(tail)
}

/// The output ends waiting for typed input: a password/challenge prompt, or any line ending in `:` / `?` (a second login,
/// a PSMP reason or ticket question). Nothing of ours may be typed there.
fn at_input_prompt(tail: &str) -> bool {
    let t = tail.trim_end();
    crate::inject::looks_like_password_prompt(tail)
        || crate::inject::looks_like_challenge_prompt(tail)
        || t.ends_with(':')
        || t.ends_with('?')
}

/// ssh's own line when the password it sent was refused; it is about to ask again.
const RETRY_LINE: &str = "Permission denied, please try again";

/// Output since `mark` other than our own echoed probe: only fresh output from the far side earns another probe, so a
/// silent prompt we did not recognise gets one line from us, never one every two seconds.
fn new_output_since(buf: &str, mark: usize, probe_echo: &str) -> bool {
    let Some(new) = buf.get(mark..) else { return true };
    new.lines().any(|l| !l.contains(probe_echo) && !l.trim().is_empty())
}

/// The end of what ssh printed, for an error the operator can act on; the stored password is never in it.
fn last_output(buf: &str, secret: Option<&str>) -> String {
    let shown = match secret.filter(|s| !s.is_empty()) {
        Some(sec) => buf.replace(sec, "[redacted]"),
        None => buf.to_string(),
    };
    let t = shown.trim();
    let start = t.char_indices().rev().nth(299).map(|(i, _)| i).unwrap_or(0);
    t[start..].to_string()
}

pub fn open_with(
    store: &AgentSshStore,
    program: &str,
    args: &[String],
    secret: Option<Zeroizing<String>>,
    is_psmp: bool,
    ready_timeout: Duration,
) -> Result<String, String> {
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 40,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| format!("openpty failed: {e}"))?;

    let mut cmd = CommandBuilder::new(program);
    for a in args {
        cmd.arg(a);
    }
    cmd.env("TERM", "xterm-256color");
    for (k, _) in std::env::vars() {
        if k.starts_with("CLAUDE") || k == "AI_AGENT" {
            cmd.env_remove(&k);
        }
    }

    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("spawn failed: {e}"))?;
    drop(pair.slave);

    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| format!("clone reader failed: {e}"))?;
    let writer = Arc::new(Mutex::new(
        pair.master
            .take_writer()
            .map_err(|e| format!("take writer failed: {e}"))?,
    ));
    let buffer = Arc::new(Mutex::new(String::new()));
    let injected = Arc::new(AtomicBool::new(false));
    let challenge = Arc::new(AtomicBool::new(false));
    let need_inject = secret.is_some();
    let redact = secret.clone();
    let trace = Trace {
        label: OPEN_LABEL.with(|l| l.borrow().clone()),
        t0: Instant::now(),
        ready: Arc::default(),
    };
    trace.log(|| format!("open: {program} {} (psmp={is_psmp}, password armed={need_inject})", args.join(" ")));

    spawn_reader(
        reader,
        Arc::clone(&buffer),
        Arc::clone(&writer),
        secret,
        is_psmp,
        Arc::clone(&injected),
        Arc::clone(&challenge),
        trace.clone(),
    );

    // Wait for the shell to become interactive. A typed challenge (OTP) means we can't
    // proceed non-interactively. Once the password is in (or none is needed), probe with
    // a printf and wait for it to echo — that only happens at an interactive shell, so it
    // also waits out a RADIUS push the human is approving.
    let deadline = Instant::now() + ready_timeout;
    let mut seen_len = 0usize;
    let mut changed_at = Instant::now();
    // Built from `$R` on the remote (like exec markers) so the echoed probe command never
    // contains the full token — only the real printf output does.
    let rn = nonce();
    let probe = format!("__MUYAREADY{rn}__");
    let mut probed_at: Option<Instant> = None;
    let mut probe_mark = 0usize;
    let probe_echo = format!("R=__MUYAREADY{rn};");
    let shown = |b: &str| last_output(b, redact.as_deref().map(String::as_str));
    let mut probes = 0u32;
    let mut held: Option<&'static str> = None;
    let fail = |why: &str, msg: String| {
        trace.log(|| format!("FAILED ({why}): {msg}"));
        Err(msg)
    };
    loop {
        if challenge.load(Ordering::Relaxed) {
            let _ = kill_child(child);
            return Err(
                "PSMP asked for a 2FA/OTP challenge — a persistent session can't answer it \
                 non-interactively; the connection was closed."
                    .into(),
            );
        }
        let (blen, tail) = buffer.lock().map(|b| (b.len(), b.clone())).unwrap_or_default();
        if tail.contains(&probe) {
            trace.ready.store(true, Ordering::Relaxed);
            trace.log(|| format!("shell ready after {probes} probe(s)"));
            break;
        }
        let was_injected = injected.load(Ordering::Relaxed);
        if was_injected && tail.contains(RETRY_LINE) {
            let _ = kill_child(child);
            return fail("rejected", format!(
                "the password was rejected; the connection was closed and NOT retried (check the stored password and \
                 whether the account is locked). Last output: {}",
                shown(&tail)
            ));
        }
        if let (true, true, Some(who)) = (was_injected, is_psmp, crate::inject::psmp_target_refusal(&tail)) {
            let _ = kill_child(child);
            return fail("target refused", crate::inject::psmp_target_refusal_message(&who));
        }
        if was_injected && is_psmp && crate::inject::looks_like_challenge_prompt(&tail) {
            let _ = kill_child(child);
            return fail(
                "challenge after password",
                "PSMP asked for a 2FA/OTP challenge after the password — a persistent session can't answer it \
                 non-interactively; the connection was closed."
                    .into(),
            );
        }
        if let Ok(Some(status)) = child.try_wait() {
            std::thread::sleep(Duration::from_millis(300)); // let the reader drain ssh's last words
            let tail = buffer.lock().map(|b| b.clone()).unwrap_or_default();
            if let (true, Some(who)) = (is_psmp, crate::inject::psmp_target_refusal(&tail)) {
                return fail("target refused", crate::inject::psmp_target_refusal_message(&who));
            }
            return fail("ssh exited", format!("ssh exited (code {}) before the shell was ready: {}", status.exit_code(), shown(&tail)));
        }
        if Instant::now() > deadline {
            let _ = kill_child(child);
            return fail("timeout", format!(
                "timed out waiting for the remote shell (a login push awaiting approval, or a prompt Muya does not \
                 answer). Last output: {}",
                shown(&tail)
            ));
        }
        // Only start probing once the password is in (writing during the password prompt
        // would feed the probe into the password field). Re-probe periodically so a probe
        // that lands mid-push still gets retried.
        if blen != seen_len {
            seen_len = blen;
            changed_at = Instant::now();
        }
        let can_probe = may_probe(need_inject, injected.load(Ordering::Relaxed), &tail, changed_at.elapsed());
        let again = probed_at.map_or(true, |t| t.elapsed() > Duration::from_secs(2) && new_output_since(&tail, probe_mark, &probe_echo));
        let why_held = if !can_probe {
            Some(if need_inject && !injected.load(Ordering::Relaxed) {
                "waiting for the password prompt"
            } else if at_input_prompt(&tail) {
                "output ends at a prompt; typing nothing there"
            } else {
                "waiting for the output to go quiet"
            })
        } else if !again {
            Some("waiting for new output before probing again")
        } else {
            None
        };
        if why_held != held {
            if let Some(w) = why_held {
                trace.log(|| format!("probe held: {w} (screen ends {})", printable(&tail_end(&tail), redact.as_deref().map(String::as_str), 120)));
            }
            held = why_held;
        }
        if can_probe && again {
            probes += 1;
            trace.log(|| format!("probe #{probes} sent"));
            if let Ok(mut w) = writer.lock() {
                // Build the token from $R so the echoed command doesn't contain the full
                // `probe` (echo shows `%s__`, output shows `__MUYAREADY<rn>__`).
                let _ = w.write_all(
                    format!("R=__MUYAREADY{rn}; printf '\\n%s__\\n' \"$R\"\n").as_bytes(),
                );
                let _ = w.flush();
            }
            probed_at = Some(Instant::now());
            probe_mark = blen;
        }
        std::thread::sleep(POLL);
    }

    // Drop everything up to and including the ready-probe echo so the first exec's buffer
    // scan starts clean.
    if let Ok(mut b) = buffer.lock() {
        if let Some(pos) = b.rfind(&probe) {
            let cut = pos + probe.len();
            b.drain(..cut);
        }
    }

    let session_id = format!("agentssh:{}", nonce());
    trace.log(|| format!("opened as {session_id}"));
    store.0.lock().unwrap().insert(
        session_id.clone(),
        Session {
            writer,
            buffer,
            child,
            _master: pair.master,
            last_used: Mutex::new(Instant::now()),
        },
    );
    Ok(session_id)
}

/// A session around `program` on a fresh PTY WITHOUT the shell-ready probe (no password, no echo handshake): the building
/// block of the idle-reaper tests, which need a live child to reap but no remote shell. Returns the id and the child's pid.
pub fn spawn_unprobed(store: &AgentSshStore, program: &str, args: &[String]) -> Result<(String, Option<u32>), String> {
    let pair = native_pty_system()
        .openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 })
        .map_err(|e| format!("openpty failed: {e}"))?;
    let mut cmd = CommandBuilder::new(program);
    for a in args {
        cmd.arg(a);
    }
    cmd.cwd("/");
    let child = pair.slave.spawn_command(cmd).map_err(|e| format!("spawn failed: {e}"))?;
    drop(pair.slave);
    let pid = child.process_id();
    let writer: Arc<Mutex<Box<dyn Write + Send>>> = Arc::new(Mutex::new(pair.master.take_writer().map_err(|e| e.to_string())?));
    let id = format!("agentssh:{}", nonce());
    store.0.lock().unwrap().insert(
        id.clone(),
        Session { writer, buffer: Arc::new(Mutex::new(String::new())), child, _master: pair.master, last_used: Mutex::new(Instant::now()) },
    );
    Ok((id, pid))
}

/// How many sessions the store holds.
pub fn session_count(store: &AgentSshStore) -> usize {
    store.0.lock().unwrap().len()
}

/// Mark `id` used `age` ago (a clock seam for the reaper tests: no need to wait out a real timeout).
pub fn set_last_used_ago(store: &AgentSshStore, id: &str, age: Duration) {
    if let Some(s) = store.0.lock().unwrap().get(id) {
        *s.last_used.lock().unwrap() = Instant::now().checked_sub(age).unwrap_or_else(Instant::now);
    }
}

/// The command's first word for the log, or `<cmd>`: a leading `VAR=value` or any odd word may be a substituted secret.
fn program_word(command: &str) -> &str {
    let w = command.split_whitespace().next().unwrap_or("");
    let plain = !w.is_empty() && w.len() <= 64 && w.chars().all(|c| c.is_ascii_alphanumeric() || "_./-".contains(c));
    if plain { w } else { "<cmd>" }
}

/// Run one command inside an open session, framed by begin/end sentinels, and return its
/// output + exit code. Preserves shell state between calls.
pub fn exec(
    store: &AgentSshStore,
    session_id: &str,
    command: &str,
    timeout: Option<Duration>,
) -> Result<ExecOutput, String> {
    let timeout = timeout.unwrap_or(DEFAULT_EXEC_TIMEOUT);
    let t0 = Instant::now();
    // The command text may carry a token: log its program word and length only.
    let what = format!("{} ({} chars)", program_word(command), command.len());
    let done = |rc: i32, bytes: usize, timed_out: bool| {
        if crate::debuglog::enabled() {
            crate::debuglog::log(&format!(
                "[ssh-session {session_id}] exec {what} -> rc={rc} out={bytes}B timedOut={timed_out} in {}ms",
                t0.elapsed().as_millis()
            ));
        }
    };
    // Clone the Arc'd handles out and drop the map lock immediately — a command can run
    // for up to `timeout` (minutes), and holding the STORE-WIDE lock for that whole span
    // would block every other session's open/exec/close and the idle reaper behind it.
    let (writer, buffer) = {
        let mut sessions = store.0.lock().unwrap();
        let s = sessions
            .get_mut(session_id)
            .ok_or_else(|| format!("no open session '{session_id}'"))?;
        if let Some(status) = s
            .child
            .try_wait()
            .map_err(|e| format!("could not check SSH session: {e}"))?
        {
            let code = status.exit_code();
            sessions.remove(session_id);
            return Err(format!("SSH session exited with code {code}; open a new session"));
        }
        *s.last_used.lock().unwrap() = Instant::now();
        (Arc::clone(&s.writer), Arc::clone(&s.buffer))
    };
    let n = nonce();
    // Mark where this exec's output starts, then write the framed command. The marker is
    // built from `$M` on the remote so the echoed input line never contains a FULL marker
    // (echo shows `%sB__`, output shows `__MUYA<n>B__`). One line → no continuation prompt.
    let mark = buffer.lock().map(|b| b.len()).unwrap_or(0);
    let line = format!(
        "M=__MUYA{n}; printf '\\n%sB__\\n' \"$M\"; {command}; printf '\\n%sE:%d__\\n' \"$M\" \"$?\"\n"
    );
    {
        let mut w = writer.lock().map_err(|_| "writer poisoned".to_string())?;
        if let Err(e) = w.write_all(line.as_bytes()).and_then(|_| w.flush()) {
            drop(w);
            let _ = close(store, session_id);
            return Err(format!("SSH session closed while sending command: {e}"));
        }
    }
    let end_prefix = format!("__MUYA{n}E:");
    let deadline = Instant::now() + timeout;
    loop {
        {
            let b = buffer.lock().unwrap_or_else(|e| e.into_inner());
            let region = &b[mark.min(b.len())..];
            if region.contains(&end_prefix) {
                if let Some((out, rc)) = extract_framed(region, &n) {
                    done(rc, out.len(), false);
                    return Ok(ExecOutput {
                        stdout: out,
                        exit_code: rc,
                        timed_out: false,
                    });
                }
            }
        }
        if Instant::now() > deadline {
            // Interrupt the stuck command so the session stays usable (Ctrl-C + resync).
            if let Ok(mut w) = writer.lock() {
                let _ = w.write_all(b"\x03");
                let _ = w.flush();
            }
            let partial = buffer
                .lock()
                .map(|b| {
                    let r = &b[mark.min(b.len())..];
                    // best-effort: strip up to the begin marker if present
                    match r.find(&format!("__MUYA{n}B__")) {
                        Some(i) => r[i..].trim_matches(['\r', '\n']).to_string(),
                        None => r.trim_matches(['\r', '\n']).to_string(),
                    }
                })
                .unwrap_or_default();
            done(-1, partial.len(), true);
            return Ok(ExecOutput {
                stdout: partial,
                exit_code: -1,
                timed_out: true,
            });
        }
        std::thread::sleep(POLL);
    }
}

pub fn close(store: &AgentSshStore, session_id: &str) -> Result<(), String> {
    let mut sessions = store.0.lock().unwrap();
    match sessions.remove(session_id) {
        Some(s) => {
            let _ = kill_child(s.child);
            crate::debuglog::log(&format!("[ssh-session {session_id}] closed"));
            Ok(())
        }
        None => Err(format!("no open session '{session_id}'")),
    }
}

/// Close every session idle longer than `idle_timeout`. Called periodically by a
/// background task (`lib.rs`) so an agent that opens a session and never closes it
/// (crash, context reset, just forgetting) doesn't leak the PTY/PSMP connection for
/// the life of the app. Returns the ids it closed, for logging.
pub fn reap_idle(store: &AgentSshStore, idle_timeout: Duration) -> Vec<String> {
    let stale: Vec<String> = {
        let sessions = store.0.lock().unwrap();
        sessions
            .iter()
            .filter(|(_, s)| {
                s.last_used
                    .lock()
                    .map(|t| t.elapsed() >= idle_timeout)
                    .unwrap_or(false)
            })
            .map(|(id, _)| id.clone())
            .collect()
    };
    for id in &stale {
        let _ = close(store, id);
    }
    stale
}

fn kill_child(mut child: Box<dyn Child + Send + Sync>) -> Result<(), String> {
    let _ = child.kill();
    let _ = child.wait();
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn buffer_trim_is_utf8_safe() {
        // 2-byte chars so any odd cut lands mid-char.
        let mut s = "ü".repeat(BUFFER_CAP);
        crate::inject::trim_prompt_tail(&mut s, BUFFER_CAP);
        assert!(s.len() <= BUFFER_CAP);
        let mut t = "ğ".repeat(400) + "x";
        crate::inject::trim_prompt_tail(&mut t, 511);
        assert!(t.len() <= 511);
    }
    use super::*;

    #[test]
    fn extract_framed_pulls_output_and_rc() {
        // The echoed command line (with `%sB__`) must NOT be mistaken for the real marker.
        let text = "M=__MUYA9f; printf '%sB__' ...\n__MUYA9fB__\nhello world\n__MUYA9fE:0__\n";
        let (out, rc) = extract_framed(text, "9f").unwrap();
        assert_eq!(out, "hello world");
        assert_eq!(rc, 0);
    }

    #[test]
    fn extract_framed_nonzero_exit_and_empty_output() {
        let text = "__MUYA9fB__\n__MUYA9fE:1__";
        let (out, rc) = extract_framed(text, "9f").unwrap();
        assert_eq!(out, "");
        assert_eq!(rc, 1);
    }

    #[test]
    fn extract_framed_none_without_end() {
        assert!(extract_framed("__MUYA9fB__\npartial output no end", "9f").is_none());
    }

    // End-to-end over a LOCAL bash PTY (no ssh/PSMP): proves the session mechanism —
    // ready-probe, framed exec, output capture, and STATE PRESERVATION between commands.
    #[test]
    #[ignore = "spawns a real bash PTY; run explicitly"]
    fn local_bash_session_execs_and_preserves_state() {
        let store = AgentSshStore::default();
        let sid = open(&store, "bash", &[], None, false).expect("open bash session");
        let a = exec(&store, &sid, "echo hello", Some(Duration::from_secs(8))).unwrap();
        assert_eq!(a.stdout, "hello");
        assert_eq!(a.exit_code, 0);
        exec(&store, &sid, "cd /tmp", None).unwrap();
        let b = exec(&store, &sid, "pwd", None).unwrap();
        assert!(b.stdout.contains("/tmp"), "state preserved: {:?}", b.stdout);
        let c = exec(&store, &sid, "false", None).unwrap();
        assert_eq!(c.exit_code, 1);
        close(&store, &sid).unwrap();
        assert!(exec(&store, &sid, "echo x", None).is_err()); // closed
    }

    // Idle reaper: a session untouched past the timeout is closed; one used more
    // recently is left alone. Real bash PTY (same reason as the test above).
    #[test]
    #[ignore = "spawns a real bash PTY; run explicitly"]
    fn reap_idle_closes_only_sessions_past_the_timeout() {
        let store = AgentSshStore::default();
        let stale = open(&store, "bash", &[], None, false).expect("open stale session");
        let fresh = open(&store, "bash", &[], None, false).expect("open fresh session");
        exec(&store, &fresh, "echo hi", Some(Duration::from_secs(8))).unwrap();

        // Backdate the stale session's last_used — same-module test, so the private
        // field is directly reachable (no need to actually wait out a real timeout).
        {
            let sessions = store.0.lock().unwrap();
            let s = sessions.get(&stale).unwrap();
            *s.last_used.lock().unwrap() = Instant::now() - Duration::from_secs(3600);
        }

        let closed = reap_idle(&store, Duration::from_secs(1800));
        assert_eq!(closed, vec![stale.clone()]);
        assert!(
            exec(&store, &stale, "echo x", None).is_err(),
            "stale session reaped"
        );
        assert!(
            exec(&store, &fresh, "echo x", Some(Duration::from_secs(8))).is_ok(),
            "recently-used session must survive"
        );
        close(&store, &fresh).unwrap();
    }

    fn alive(pid: u32) -> bool {
        // signal 0 = "does this process exist" (a reaped child is gone, a zombie would still answer)
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }

    /// The idle reaper closes the session past the timeout and leaves a recently used one; the closed one's child is
    /// killed AND waited for (no zombie), the other keeps running. Real PTY children (`sleep`), no shell, no env needed.
    #[test]
    fn reap_idle_closes_only_idle_sessions_and_reaps_their_child() {
        let store = AgentSshStore::default();
        let (idle, idle_pid) = spawn_unprobed(&store, "/bin/sleep", &["600".into()]).expect("idle child");
        let (busy, busy_pid) = spawn_unprobed(&store, "/bin/sleep", &["600".into()]).expect("busy child");
        let (idle_pid, busy_pid) = (idle_pid.unwrap(), busy_pid.unwrap());
        assert!(alive(idle_pid) && alive(busy_pid));
        set_last_used_ago(&store, &idle, Duration::from_secs(3600));
        set_last_used_ago(&store, &busy, Duration::from_secs(60));

        let closed = reap_idle(&store, IDLE_TIMEOUT);
        assert_eq!(closed, vec![idle.clone()]);
        assert_eq!(session_count(&store), 1, "only the busy session is left");
        assert!(!alive(idle_pid), "the idle session's child is killed and reaped");
        assert!(alive(busy_pid), "the busy session's child still runs");
        assert!(exec(&store, &idle, "echo x", None).is_err(), "the idle session id is gone");

        close(&store, &busy).unwrap();
        assert!(!alive(busy_pid));
        assert_eq!(session_count(&store), 0);
    }

    #[test]
    fn buffer_cap_is_512k_and_idle_timeout_30_minutes() {
        assert_eq!(BUFFER_CAP, 512 * 1024);
        assert_eq!(IDLE_TIMEOUT, Duration::from_secs(30 * 60));
    }

    #[test]
    fn exec_detects_and_removes_a_session_whose_ssh_process_exited() {
        let store = AgentSshStore::default();
        let (id, _) = spawn_unprobed(&store, "/bin/sh", &["-c".into(), "exit 7".into()]).unwrap();
        let status = store
            .0
            .lock()
            .unwrap()
            .get_mut(&id)
            .unwrap()
            .child
            .wait()
            .unwrap();
        assert_eq!(status.exit_code(), 7);

        let err = match exec(&store, &id, "echo must-not-run", Some(Duration::from_secs(1))) {
            Err(err) => err,
            Ok(_) => panic!("an exited SSH session must not accept another command"),
        };
        assert!(err.contains("SSH session exited with code 7"), "{err}");
        assert_eq!(session_count(&store), 0, "dead sessions leave the store immediately");
    }

    fn secret(s: &str) -> Option<Zeroizing<String>> {
        Some(Zeroizing::new(s.to_string()))
    }

    #[test]
    fn probe_gate_keeps_the_password_path_and_adds_the_quiet_login() {
        let q = Duration::from_secs(3);
        // password path: with a secret armed and not yet injected, a prompt (or no output) never lets the probe go
        assert!(!may_probe(true, false, "u@h's password: ", q));
        assert!(!may_probe(true, false, "", q), "no output at all: nothing to go on, nothing is written");
        assert!(!may_probe(true, false, "Last login\n$ ", Duration::from_millis(100)), "not quiet long enough");
        assert!(may_probe(true, true, "anything", q), "after the injection the probe goes once the output is quiet");
        assert!(!may_probe(true, true, "anything", Duration::ZERO), "but not while output may still be coming");
        assert!(may_probe(false, false, "", Duration::ZERO), "no secret: as before");
        // the addition: a quiet shell with output and no prompt (key login, reused connection)
        assert!(may_probe(true, false, "Last login: today\n$ ", q));
        assert!(!may_probe(true, false, "Enter your RADIUS passcode: ", q), "a challenge is never probed over");
    }

    #[test]
    fn nothing_is_typed_at_a_prompt_even_after_the_injection() {
        assert!(!may_probe(true, true, "u@h's password: ", Duration::ZERO), "a second password prompt");
        assert!(!may_probe(true, true, "Reason for access: ", Duration::ZERO), "an unknown question");
        assert!(!may_probe(true, true, "Continue? ", Duration::ZERO));
        assert!(may_probe(true, true, "Authorized uses only.\r\n$ ", Duration::from_secs(3)), "a quiet shell");
        assert!(!new_output_since("abc\nR=__MUYAREADYx; printf\n", 4, "R=__MUYAREADYx;"), "our own echo is not new output");
        assert!(new_output_since("abc\nR=__MUYAREADYx; printf\n$ ", 4, "R=__MUYAREADYx;"), "a prompt after it is");
        let shown = last_output(&format!("{}Password: S3cret-Pw\r\nPermission denied", "ş".repeat(400)), Some("S3cret-Pw"));
        assert!(!shown.contains("S3cret-Pw") && shown.ends_with("Permission denied") && shown.chars().count() == 300, "{shown}");
    }

    /// The lockout seen on PSMP: after the password, a second password prompt. Nothing more may reach it, and the open
    /// must stop with what was on screen. The child logs every line it reads.
    #[test]
    fn a_second_password_prompt_gets_nothing_and_the_error_shows_it() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("read.txt");
        let script = format!(
            "printf 'u@psmp password: '; read -r A; echo \"$A\" >> '{l}'; echo 'Authorized uses only.'; printf 'Password: '; \
             while read -r B; do echo \"$B\" >> '{l}'; done",
            l = log.display()
        );
        let store = AgentSshStore::default();
        let err = open_with(&store, "/bin/sh", &["-c".into(), script], secret("Pw-Once-4"), true, Duration::from_secs(6)).unwrap_err();
        let lines = std::fs::read_to_string(&log).unwrap();
        assert_eq!(lines.lines().collect::<Vec<_>>(), vec!["Pw-Once-4"], "only the password, typed once: {lines:?}");
        assert!(err.contains("Last output") && err.contains("Password:") && !err.contains("Pw-Once-4"), "{err}");
    }

    /// Same, with a pause between the banner and the second prompt: no probe may slip in during the gap.
    #[test]
    fn a_late_second_prompt_still_gets_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("read.txt");
        let script = format!(
            "printf 'u@psmp password: '; read -r A; echo \"$A\" >> '{l}'; echo 'Authorized uses only.'; sleep 1; \
             printf 'Password: '; while read -r B; do echo \"$B\" >> '{l}'; done",
            l = log.display()
        );
        let store = AgentSshStore::default();
        let _ = open_with(&store, "/bin/sh", &["-c".into(), script], secret("Pw-Late-7"), true, Duration::from_secs(6)).unwrap_err();
        let lines = std::fs::read_to_string(&log).unwrap();
        assert_eq!(lines.lines().collect::<Vec<_>>(), vec!["Pw-Late-7"], "a probe slipped into the gap: {lines:?}");
    }

    /// The debug log must tell the whole login story (prompt seen, password sent, why nothing more was typed, how it
    /// ended, what was on screen) and never the password.
    #[test]
    fn the_login_trace_explains_a_failed_open_without_the_password() {
        let _g = crate::debuglog::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dbg.log");
        crate::debuglog::set(true, path.to_str().unwrap());
        let script = "printf 'u@psmp password: '; read -r A; echo 'Authorized uses only.'; printf 'Password: '; \
                      while read -r B; do :; done"
            .to_string();
        let store = AgentSshStore::default();
        OPEN_LABEL.with(|l| *l.borrow_mut() = "srv_test".into());
        let r = open_with(&store, "/bin/sh", &["-c".into(), script], secret("Tr4ce-Pw-8"), true, Duration::from_secs(6));
        OPEN_LABEL.with(|l| l.borrow_mut().clear());
        crate::debuglog::set(false, path.to_str().unwrap());
        assert!(r.is_err());
        let log = std::fs::read_to_string(&path).unwrap();
        let mine: Vec<&str> = log.lines().filter(|l| l.contains("[ssh-session srv_test]")).collect();
        let has = |s: &str| mine.iter().any(|l| l.contains(s));
        assert!(has("open: /bin/sh") && has("psmp=true"), "start line: {log}");
        assert!(has("password prompt, sending the stored password") && has("u@psmp password:"), "injection: {log}");
        assert!(has("Authorized uses only."), "the banner as output: {log}");
        assert!(has("probe held: output ends at a prompt") && has("Password:"), "why nothing was typed: {log}");
        assert!(has("FAILED (timeout)"), "the outcome: {log}");
        assert!(!log.contains("Tr4ce-Pw-8"), "the password reached the log: {log}");
    }

    /// ssh's own rejection: stop at once, never answer its second prompt.
    #[test]
    fn a_rejected_password_stops_the_open_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("read.txt");
        let script = format!(
            "printf 'u@h password: '; read -r A; echo \"$A\" >> '{l}'; echo 'Permission denied, please try again.'; \
             printf 'u@h password: '; while read -r B; do echo \"$B\" >> '{l}'; done",
            l = log.display()
        );
        let store = AgentSshStore::default();
        let t = Instant::now();
        let err = open_with(&store, "/bin/sh", &["-c".into(), script], secret("Pw-Wrong-5"), false, Duration::from_secs(20)).unwrap_err();
        assert!(err.contains("rejected") && t.elapsed() < Duration::from_secs(5), "{err} after {:?}", t.elapsed());
        assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 1, "one attempt only");
    }

    /// PSMP takes the vault password, then the TARGET refuses PSMP's login: the error names that, not a raw tail.
    #[test]
    fn a_target_refusing_psmp_is_named_in_the_error() {
        let store = AgentSshStore::default();
        let script = "printf '(v@u@t@p) Vault Password: '; read -r PW; printf '\\r\\nThis session is being recorded\\r\\n\
                      Authorized uses only.ops@t.corp: Permission denied (publickey,password).\\r\\n'; exit 255"
            .to_string();
        let t = Instant::now();
        let err = open_with(&store, "/bin/sh", &["-c".into(), script], secret("Pw-7"), true, Duration::from_secs(20)).unwrap_err();
        assert!(err.contains("target server t.corp refused") && t.elapsed() < Duration::from_secs(5), "{err}");
    }

    /// ssh that dies before a shell (refused, host key) is reported with its own words, not after the full timeout.
    #[test]
    fn an_early_ssh_exit_is_reported_with_its_output() {
        let store = AgentSshStore::default();
        let t = Instant::now();
        let script = "echo 'ssh: connect to host x port 22: Connection refused'; exit 255".to_string();
        let err = open_with(&store, "/bin/sh", &["-c".into(), script], secret("Pw-6"), true, Duration::from_secs(20)).unwrap_err();
        assert!(err.contains("Connection refused") && t.elapsed() < Duration::from_secs(5), "{err}");
    }

    /// A password server still injects and opens (a child that asks for the password and logs what it reads).
    #[test]
    fn the_exec_log_never_names_an_env_assignment_or_odd_word() {
        assert_eq!(program_word("kubectl get pods"), "kubectl");
        assert_eq!(program_word("/usr/bin/env ls"), "/usr/bin/env");
        assert_eq!(program_word("API_KEY=s3cr3t curl https://x"), "<cmd>");
        assert_eq!(program_word("echo"), "echo");
        assert_eq!(program_word("'s3cr3t'|base64"), "<cmd>");
        assert_eq!(program_word(""), "<cmd>");
    }

    #[test]
    fn a_password_prompt_is_answered_once_and_the_session_opens() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("read.txt");
        let script = format!("printf 'user@host password: '; read -r PW; echo \"$PW\" > '{}'; echo Welcome; exec sh", log.display());
        let store = AgentSshStore::default();
        let id = open_with(&store, "/bin/sh", &["-c".into(), script], secret("Pw-Inject-1"), false, Duration::from_secs(20)).expect("opens");
        assert_eq!(std::fs::read_to_string(&log).unwrap().trim(), "Pw-Inject-1", "the password was injected on the prompt");
        close(&store, &id).unwrap();
    }

    /// A key-only login prints no password prompt: the session opens and the password is NEVER written (the child logs its stdin).
    #[test]
    fn a_login_without_a_prompt_opens_and_never_gets_the_password() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("stdin.txt");
        let script = format!("echo 'Last login: today'; tee '{}' | sh", log.display());
        let store = AgentSshStore::default();
        let id = open_with(&store, "/bin/sh", &["-c".into(), script], secret("Pw-Never-Sent-2"), false, Duration::from_secs(30)).expect("opens without a prompt");
        let seen = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(!seen.contains("Pw-Never-Sent-2"), "the password was written to a login that never asked: {seen:?}");
        close(&store, &id).unwrap();
    }

    /// No output, no prompt: nothing is written at all (no probe, no password) and the open fails at the timeout.
    #[test]
    fn silence_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("stdin.txt");
        let script = format!("cat > '{}'", log.display());
        let store = AgentSshStore::default();
        let r = open_with(&store, "/bin/sh", &["-c".into(), script], secret("Pw-Silent-3"), false, Duration::from_secs(4));
        assert!(r.is_err(), "times out");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(std::fs::read_to_string(&log).unwrap_or_default(), "", "nothing was written to a silent login");
    }

    #[test]
    fn the_login_trace_ends_at_shell_ready() {
        let _g = crate::debuglog::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dbg.log");
        crate::debuglog::set(true, path.to_str().unwrap());
        let store = AgentSshStore::default();
        OPEN_LABEL.with(|l| *l.borrow_mut() = "srv_ready".into());
        let id = open_with(&store, "/bin/sh", &["-c".into(), "echo 'Last login: today'; exec sh".into()], None, false, Duration::from_secs(30)).expect("opens");
        OPEN_LABEL.with(|l| l.borrow_mut().clear());
        let got = exec(&store, &id, "echo after-ready-$((40+2))", None);
        close(&store, &id).unwrap();
        crate::debuglog::set(false, path.to_str().unwrap());
        assert!(got.unwrap().stdout.contains("after-ready-42"));
        let log = std::fs::read_to_string(&path).unwrap();
        let mine: Vec<&str> = log.lines().filter(|l| l.contains("[ssh-session srv_ready]")).collect();
        assert!(mine.iter().any(|l| l.contains("Last login: today")) && mine.iter().any(|l| l.contains("shell ready")), "{log}");
        assert!(!log.contains("after-ready-42"), "work in the shell reached the log: {log}");
    }
}

//! opencode CLI integration — the second agent Muya can run alongside Claude Code.
//!
//! opencode (https://opencode.ai) is a terminal coding agent with the same shape as
//! Claude Code — a TUI in a PTY — but a different CLI surface. The differences that
//! actually drive this module:
//!
//! | | Claude Code | opencode |
//! |---|---|---|
//! | auto-approve | `--dangerously-skip-permissions` | `--auto` |
//! | list sessions | `claude agents --json` | `opencode session list --format json` |
//! | resume | `--resume <id>` | `--session <id>` |
//! | name a TUI session | `--name <name>` | **no equivalent** |
//! | MCP config | `~/.claude.json` → `mcpServers` | `~/.config/opencode/opencode.json` → `mcp` |
//!
//! The missing `--name` is the one that shapes the design: a Claude session can be
//! addressed later by the name it was launched with, an opencode session cannot. So
//! opencode sessions are addressed by their MUYA TAB name instead. That costs
//! nothing, because message delivery types into the PTY (`broker.rs` `deliver:"muya"`
//! → `muya://deliver-message`) rather than going through the CLI.

use std::process::Command;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A slow or stuck opencode must never hold up anything else (the Claude rows, the Claude probe in `agents.bins`). opencode 2.x
/// talks to one managed background service per machine on a fixed port; when that port belongs to something else, every
/// `opencode session list` waits ~20 s and fails. So opencode answers are produced on a background thread, reused for their TTL,
/// and the first caller waits at most `wait` for the first answer, then always takes the last good one at once (empty before the first).
pub(crate) struct Refresher<T> {
    state: Mutex<RefreshState<T>>,
    done: Condvar,
}

struct RefreshState<T> {
    value: T,
    fresh_until: Option<Instant>,
    running: bool,
    /// A caller already waited for the first answer and gave up: later ones do not wait again.
    gave_up: bool,
}

impl<T: Clone + Send + 'static> Refresher<T> {
    pub(crate) fn new(initial: T) -> Self {
        Self { state: Mutex::new(RefreshState { value: initial, fresh_until: None, running: false, gave_up: false }), done: Condvar::new() }
    }

    /// The cached value while fresh; else start one refresh (`compute` returns the value and how long it stays fresh) and wait
    /// up to `wait` for it (`compute` gets the last value, to keep it when the refresh fails). A refresh still running after that keeps going; its result is used by the next call.
    pub(crate) fn get(&'static self, wait: Duration, compute: fn(T) -> (T, Duration)) -> T {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.fresh_until.is_some_and(|t| Instant::now() < t) {
            return st.value.clone();
        }
        if !st.running {
            st.running = true;
            let prev = st.value.clone();
            std::thread::spawn(move || {
                struct Done<'a, T>(&'a Refresher<T>);
                impl<T> Drop for Done<'_, T> {
                    fn drop(&mut self) {
                        let mut st = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
                        st.running = false;
                        self.0.done.notify_all();
                    }
                }
                let guard = Done(self);
                let (value, ttl) = compute(prev);
                {
                    let mut st = guard.0.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.value = value;
                    st.fresh_until = Some(Instant::now() + ttl);
                }
            });
        }
        // Only the very first answer is worth waiting for. Once one has been produced, a stale value is served at once while
        // the refresh runs, so a stuck opencode costs the Claude rows nothing after that.
        if st.fresh_until.is_some() || st.gave_up {
            return st.value.clone();
        }
        let (mut st, _) = self.done.wait_timeout_while(st, wait, |s| s.running).unwrap_or_else(|e| e.into_inner());
        if st.running {
            st.gave_up = true;
        }
        st.value.clone()
    }
}

/// Longest one opencode CLI call may run before it is killed (the answer is then "could not report").
pub(crate) const CLI_TIMEOUT: Duration = Duration::from_secs(8);
/// Longest a caller waits for the FIRST opencode answer; after that a stale answer is served at once.
pub(crate) const CALLER_WAIT: Duration = Duration::from_millis(1000);

/// `cmd.output()` with a deadline: the child is killed when it outlives `limit`.
pub(crate) fn output_capped(cmd: &mut Command, limit: Duration) -> std::io::Result<std::process::Output> {
    output_within(cmd, limit, u64::MAX - 1)
}

/// `output_capped`, and an error when the child writes more than `most` bytes. No more than that is ever in memory.
pub(crate) fn output_within(cmd: &mut Command, limit: Duration, most: u64) -> std::io::Result<std::process::Output> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let mut out = child.stdout.take().map(|r| r.take(most + 1));
    let mut err = child.stderr.take().map(|r| r.take(most + 1));
    let o = std::thread::spawn(move || { let mut b = Vec::new(); if let Some(r) = out.as_mut() { let _ = r.read_to_end(&mut b); } b });
    let e = std::thread::spawn(move || { let mut b = Vec::new(); if let Some(r) = err.as_mut() { let _ = r.read_to_end(&mut b); } b });
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "opencode did not answer in time"));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let (stdout, stderr) = (o.join().unwrap_or_default(), e.join().unwrap_or_default());
    if stdout.len().max(stderr.len()) as u64 > most {
        return Err(std::io::Error::new(std::io::ErrorKind::FileTooLarge, format!("the answer is larger than {} MB", most >> 20)));
    }
    Ok(std::process::Output { status, stdout, stderr })
}

/// Auto-approve flag — opencode's analogue of `--dangerously-skip-permissions`.
/// "Auto-approve permissions that are not explicitly denied."
pub const AUTO_FLAG: &str = "--auto";

/// How long a FAILED resolution stays cached. Long enough that the session list,
/// polled every few seconds, does not shell out to a missing binary on every tick;
/// short enough that installing opencode takes effect without restarting the app.
const RESOLVE_RETRY: std::time::Duration = std::time::Duration::from_secs(60);

/// Resolve the `opencode` binary, probing the CAPABILITY we need rather than mere
/// existence.
///
/// L48, learned the hard way on the Claude side: a stale binary earlier on PATH
/// exists, runs, and answers `--version` happily while rejecting the one flag the
/// feature depends on. Checking that the path resolves proves nothing.
///
/// A SUCCESS is cached for the life of the process; a FAILURE is only cached for
/// `RESOLVE_RETRY`. That asymmetry is the point. This used to be a plain
/// `OnceLock`, which made the first probe final — and the first probe is exactly
/// the fragile one: Muya is usually already running when opencode gets installed,
/// and opencode runs `brew upgrade opencode` on its own startup, which unlinks and
/// relinks `/opt/homebrew/bin/opencode` while we may be probing it. Either way the
/// process cached "no opencode here" forever, and the user saw a running opencode
/// session that never appeared in Sessions or in `list_sessions`, with an app
/// restart as the only cure.
pub fn opencode_bin() -> String {
    static CACHE: OnceLock<Mutex<Option<Resolved>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));

    // A poisoned lock must not disable opencode outright — resolve uncached rather
    // than hand back a name that was never probed.
    let Ok(mut slot) = cache.lock() else {
        return resolve_opencode_bin().bin;
    };
    if let Some(prev) = slot.as_ref() {
        if still_usable(prev) {
            return prev.bin.clone();
        }
    }
    let resolved = resolve_opencode_bin();
    let bin = resolved.bin.clone();
    *slot = Some(resolved);
    bin
}

/// The absolute path of an opencode that passed the capability probe, or None.
///
/// Never waits long: the probe runs on a background thread and a caller takes the last good answer after `CALLER_WAIT`
/// (None before the first), so a slow opencode cannot delay `agents.bins` and with it the Claude probe.
pub fn opencode_usable() -> Option<String> {
    static USABLE: OnceLock<Refresher<Option<String>>> = OnceLock::new();
    USABLE.get_or_init(|| Refresher::new(None)).get(CALLER_WAIT, |prev| match opencode_usable_uncached() {
        Some(found) => (Some(found), Duration::from_secs(60)),
        None => (prev.filter(|p| std::path::Path::new(p).is_file()), Duration::from_secs(15)),
    })
}

/// Does this `opencode --help` text list the `--standalone` flag (opencode 2.x: "Run with a private server instead of the
/// background service")? Whole-word match on the flag, so a longer name such as `--standalone-foo` does not count.
pub fn help_lists_standalone(help: &str) -> bool {
    help_lists(help, STANDALONE_FLAG)
}

pub(crate) fn help_lists(help: &str, flag: &str) -> bool {
    help.split(|c: char| c.is_whitespace() || c == ',' || c == '|' || c == '[' || c == ']').any(|w| w == flag)
}

/// Arguments of the session-list call; `--standalone` (a private in-process server) when the binary supports it.
fn session_list_args(standalone: bool) -> Vec<&'static str> {
    let mut a = vec!["session", "list"];
    if standalone {
        a.push("--standalone");
    }
    a.extend(["--format", "json"]);
    a
}

/// `Some(answer)` when the binary ran and printed its help, `None` when it could not be asked (not installed yet, timed out).
fn probe_standalone(bin: &str) -> Option<bool> {
    // Help goes to stdout on some builds and stderr on others; a non-zero exit still prints it.
    let o = output_capped(Command::new(bin).arg("--help"), CLI_TIMEOUT).ok()?;
    Some(help_lists_standalone(&String::from_utf8_lossy(&o.stdout)) || help_lists_standalone(&String::from_utf8_lossy(&o.stderr)))
}

fn standalone_uncached(bin: &str) -> bool {
    probe_standalone(bin).unwrap_or(false)
}

/// What identifies one installed build of the binary: a `brew upgrade` swaps the file, so the answer is asked again.
pub(crate) fn binary_stamp(bin: &str) -> Option<(std::time::SystemTime, u64)> {
    let m = std::fs::metadata(bin).ok()?;
    Some((m.modified().ok()?, m.len()))
}

type StandaloneAnswer = Option<(String, (std::time::SystemTime, u64), bool)>;

/// Can the installed opencode run its TUI with a private server (`--standalone`)? opencode 2.x otherwise hands the agent to a shared
/// background service that is not a descendant of the Muya tab, so Muya cannot tell which tab a tool call comes from. Asked of
/// the binary itself (its `--help`), not guessed from a version; false for opencode 1.x (no such flag) and when no opencode is found.
///
/// DECISION (first use must be right): every command line that starts opencode asks this, and a wrong `false` on the first launch
/// after Muya starts is a tab whose Muya tools silently fail. So the first call PROBES SYNCHRONOUSLY (one `opencode --help`, capped
/// at `CLI_TIMEOUT`) instead of answering "false until the background refresh finishes"; the answer is then kept for as long as the
/// binary file is unchanged, so later calls cost one `stat`. The app asks `agents.bins` when it connects (an async call, never on its
/// main thread), which is what warms it before the first user action; muyad does not probe on its own at start. An unanswerable
/// binary (hung, killed by the timeout) is not asked again for `RETRY_AFTER`, so a stuck opencode costs one wait, not one per call.
pub fn opencode_standalone() -> bool {
    const RETRY_AFTER: Duration = Duration::from_secs(30);
    static CAP: Mutex<StandaloneAnswer> = Mutex::new(None);
    static FAILED: Mutex<Option<Instant>> = Mutex::new(None);
    // The probe runs under the lock on purpose: a second caller during the first probe waits for it instead of starting another.
    let mut slot = CAP.lock().unwrap_or_else(|e| e.into_inner());
    let bin = opencode_bin();
    let stamp = binary_stamp(&bin);
    if let (Some((b, st, ans)), Some(now)) = (slot.as_ref(), stamp) {
        if *b == bin && *st == now {
            return *ans;
        }
    }
    let mut failed = FAILED.lock().unwrap_or_else(|e| e.into_inner());
    if failed.is_some_and(|t| t.elapsed() < RETRY_AFTER) {
        return false;
    }
    let answer = probe_standalone(&bin);
    *failed = if answer.is_none() { Some(Instant::now()) } else { None };
    if let (Some(a), Some(st)) = (answer, stamp) {
        *slot = Some((bin, st, a));
    }
    answer.unwrap_or(false)
}

pub const STANDALONE_FLAG: &str = "--standalone";

/// The one place an opencode TUI command line is assembled (the Swift side's `NewAgentCommand.opencodeBase` is its twin).
/// `bin` and `session` arrive already shell-quoted; `mode_flag` is "" or e.g. `--auto`. `--standalone` goes only where the
/// installed opencode lists it, so opencode 1.x gets exactly today's command.
pub fn tui_command(bin: &str, session: Option<&str>, standalone: bool, mode_flag: &str) -> String {
    let mut parts = vec![bin.to_owned()];
    if let Some(id) = session {
        parts.extend(["--session".to_owned(), id.to_owned()]);
    }
    if standalone {
        parts.push(STANDALONE_FLAG.to_owned());
    }
    if !mode_flag.trim().is_empty() {
        parts.push(mode_flag.trim().to_owned());
    }
    parts.join(" ")
}

fn opencode_usable_uncached() -> Option<String> {
    let bin = opencode_bin();
    if bin == FALLBACK_BIN || !supports_session_list(&bin) {
        return None;
    }
    Some(if bin.contains('/') { bin } else { crate::agents::bin_via_login_shell(&bin).unwrap_or(bin) })
}

/// A resolution attempt: which binary we settled on, whether it actually answered
/// the probe, and when. `working: false` is what makes the entry retryable — the
/// binary may be a real path that merely could not answer at that moment.
struct Resolved {
    bin: String,
    working: bool,
    at: Instant,
}

/// May a cached resolution be reused? A binary that answered the probe never
/// expires — nothing about it can go stale that a re-probe would catch sooner than
/// the next failed call. A failure expires, because the thing that caused it
/// (opencode not installed yet, a `brew upgrade` mid-flight) routinely goes away
/// on its own.
fn still_usable(prev: &Resolved) -> bool {
    prev.working || prev.at.elapsed() < RESOLVE_RETRY
}

/// What resolution falls back to when it found nothing at all.
const FALLBACK_BIN: &str = "opencode";

fn resolve_opencode_bin() -> Resolved {
    resolve_with(std::env::var_os("PATH"))
}

fn resolve_with(path_var: Option<std::ffi::OsString>) -> Resolved {
    let mut candidates: Vec<String> = Vec::new();
    // The process's own PATH first (as Codex's resolver does): an absolute hit is usable, the bare name above is not, and a
    // login shell may name a different install than the one this process was started to use.
    candidates.extend(
        path_var
            .as_deref()
            .into_iter()
            .flat_map(std::env::split_paths)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join("opencode"))
            .filter(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned()),
    );
    if let Some(path) = crate::agents::bin_via_login_shell("opencode") {
        candidates.push(path);
    }
    if let Some(home) = std::env::var_os("HOME") {
        // The install script's default prefix, plus the usual node-manager layout.
        for rel in [".opencode/bin/opencode", ".local/bin/opencode"] {
            candidates.push(
                std::path::Path::new(&home)
                    .join(rel)
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    candidates.push("/opt/homebrew/bin/opencode".to_string());
    candidates.push("/usr/local/bin/opencode".to_string());
    // The bare name last: it only works through a PATH entry that is not absolute, and `opencode_usable` refuses it.
    candidates.push(FALLBACK_BIN.to_string());

    for c in &candidates {
        if supports_session_list(c) {
            return Resolved {
                bin: c.clone(),
                working: true,
                at: Instant::now(),
            };
        }
    }
    // Nothing usable. Name a real path if one at least exists, so the error the
    // caller shows points somewhere, else a bare name for a clean not-found.
    Resolved {
        bin: candidates
            .into_iter()
            .find(|c| c != FALLBACK_BIN && std::path::Path::new(c).is_file())
            .unwrap_or_else(|| FALLBACK_BIN.to_string()),
        working: false,
        at: Instant::now(),
    }
}

/// Can this binary answer `session list --format json` — the call the session list
/// is built on? An empty list (`[]`, exit 0) counts as yes: having no sessions yet
/// is not the same as being unable to report them.
fn supports_session_list(bin: &str) -> bool {
    // Asked of this very binary (not `opencode_standalone()`, which itself needs a usable binary): with the flag the list does not
    // depend on opencode 2.x's shared background service, which can be stuck on its port.
    let Ok(out) = output_capped(Command::new(bin).args(session_list_args(standalone_uncached(bin))), CLI_TIMEOUT) else {
        return false;
    };
    out.status.success() && is_session_list_answer(&out.stdout)
}

/// What a working `opencode session list --format json` prints: a JSON list, or NOTHING at all when the user has no
/// session yet (observed with 1.18.32 on a fresh HOME: exit 0 and empty stdout, not `[]`). Refusing the empty answer made
/// a first-time user's opencode look uninstalled until their first session existed.
fn is_session_list_answer(stdout: &[u8]) -> bool {
    stdout.iter().all(u8::is_ascii_whitespace) || serde_json::from_slice::<serde_json::Value>(stdout).is_ok()
}

/// The command that opens a fresh opencode TUI, auto-approving tool use — the
/// direct counterpart of `claude --dangerously-skip-permissions`.
///
/// No `--name`: opencode has no way to label a TUI session (its `--title` lives on
/// the non-interactive `run` subcommand). The caller names the Muya tab instead.
pub fn open_command() -> String {
    open_command_with(opencode_standalone())
}

pub fn open_command_with(standalone: bool) -> String {
    tui_command("opencode", None, standalone, AUTO_FLAG)
}

/// The command that resumes an existing opencode session by id.
pub fn resume_command(session_id: &str) -> String {
    resume_command_with(session_id, opencode_standalone())
}

pub fn resume_command_with(session_id: &str, standalone: bool) -> String {
    tui_command("opencode", Some(session_id), standalone, AUTO_FLAG)
}

/// One opencode session as the frontend needs it. Deliberately narrow: only the
/// fields we can actually promise.
#[derive(Debug, Clone, PartialEq)]
pub struct OpencodeSession {
    pub id: String,
    pub title: String,
    /// Millisecond epoch as a string, or empty when the CLI reported none. Same
    /// convention as `AgentSession::created_at` so both sort with one comparator.
    pub created_at: String,
    /// Where the session runs. opencode reports this as `directory`; it is what
    /// gives the row a working directory and therefore a git branch, like a
    /// Claude row's `cwd`.
    pub directory: String,
    /// When opencode created the session (ms since the epoch), from the `created` field only (`created_at` above holds the
    /// newest time the CLI reports, which moves). `None` when the CLI named none.
    pub created_ms: Option<i64>,
}

/// Parse `opencode session list --format json`.
///
/// DELIBERATELY PERMISSIVE, and that is not laziness. opencode's session JSON
/// schema is not published, and opencode is not installed on the machine this was
/// written on — so writing a strict `Deserialize` against guessed field names would
/// be inventing a contract and calling it verified. Instead: accept either a bare
/// array or an object wrapping one, try the plausible spellings for each field, and
/// skip any entry without an id rather than failing the whole list.
///
/// The cost of being wrong is therefore a missing row, never a broken session list —
/// which matters because this list is merged with the Claude one.
pub fn parse_sessions(json: &[u8]) -> Vec<OpencodeSession> {
    let Ok(root) = serde_json::from_slice::<serde_json::Value>(json) else {
        return Vec::new();
    };
    // Either `[...]` or `{"sessions": [...]}` — both shapes appear in the wild for
    // list commands, and guessing wrong should not cost the whole list.
    let items = root
        .as_array()
        .or_else(|| root.get("sessions").and_then(|s| s.as_array()))
        .or_else(|| root.get("data").and_then(|s| s.as_array()));
    let Some(items) = items else {
        return Vec::new();
    };

    items
        .iter()
        .filter_map(|item| {
            let id = first_string(item, &["id", "sessionID", "sessionId", "session_id"])?;
            if id.trim().is_empty() {
                return None;
            }
            let title = first_string(item, &["title", "name", "summary"]).unwrap_or_default();
            let created_at = first_epoch_ms(item, &["time", "updated", "created", "createdAt"]);
            let directory = first_string(item, &["directory", "cwd", "path"]).unwrap_or_default();
            let created_ms = item.get("created").and_then(|c| c.as_i64()).or_else(|| item.get("time").and_then(|t| t.get("created")).and_then(|c| c.as_i64()));
            Some(OpencodeSession {
                id,
                title,
                created_at,
                directory,
                created_ms,
            })
        })
        .collect()
}

/// First of `keys` present on `v` as a non-empty string.
fn first_string(v: &serde_json::Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(|x| x.as_str()))
        .map(|s| s.to_string())
}

/// First of `keys` readable as a millisecond epoch, returned as a string to match
/// `AgentSession::created_at`. Accepts a number, a numeric string, or a nested
/// object carrying the timestamp under a conventional sub-key (opencode's own
/// docs show a `time` object in places) — anything else yields "".
fn first_epoch_ms(v: &serde_json::Value, keys: &[&str]) -> String {
    for k in keys {
        let Some(x) = v.get(*k) else { continue };
        if let Some(n) = x.as_i64() {
            return n.to_string();
        }
        if let Some(s) = x.as_str() {
            if s.chars().all(|c| c.is_ascii_digit()) && !s.is_empty() {
                return s.to_string();
            }
        }
        if let Some(obj) = x.as_object() {
            for sub in ["updated", "created", "start"] {
                if let Some(n) = obj.get(sub).and_then(|y| y.as_i64()) {
                    return n.to_string();
                }
            }
        }
    }
    String::new()
}

/// List opencode sessions, or an empty list if opencode is unavailable.
///
/// Never an `Err`: this is merged into the Claude session list, and a machine
/// without opencode installed is the normal case, not a failure worth showing the
/// user. A genuinely broken opencode is logged, not surfaced.
///
/// Cached: `opencode session list` costs ~0.5 s of CPU per run (measured 2026-10-01)
/// and the session list is polled every few seconds, which made it the single largest
/// idle CPU cost of the app. opencode sessions appear/disappear rarely, so a result is
/// reused for LIST_TTL (NOT_INSTALLED_TTL when opencode isn't there at all).
pub fn list_sessions() -> Vec<OpencodeSession> {
    static LIST: OnceLock<Refresher<Vec<OpencodeSession>>> = OnceLock::new();
    LIST.get_or_init(|| Refresher::new(Vec::new())).get(CALLER_WAIT, |prev| match list_sessions_uncached() {
        Listed::Sessions(list) => (list, Duration::from_secs(20)),
        Listed::NotInstalled => (Vec::new(), Duration::from_secs(120)),
        // Did not answer (a stuck service, a timeout): keep the last good list and ask again soon.
        Listed::Failed => (prev, Duration::from_secs(10)),
    })
}

enum Listed {
    Sessions(Vec<OpencodeSession>),
    NotInstalled,
    Failed,
}

/// One real `opencode session list` run.
fn list_sessions_uncached() -> Listed {
    let out = output_capped(Command::new(opencode_bin()).args(session_list_args(opencode_standalone())), CLI_TIMEOUT);
    match out {
        Ok(o) if o.status.success() => Listed::Sessions(parse_sessions(&o.stdout)),
        Ok(o) => {
            crate::debuglog::log(&format!(
                "[opencode] session list exited with {}: {}",
                o.status,
                String::from_utf8_lossy(&o.stderr).trim()
            ));
            Listed::Failed
        }
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => Listed::Failed,
        Err(_) => Listed::NotInstalled, // not installed — the common case, not an error
    }
}

// ---- the running TUI: screen state and session id -----------------------------------------------------------------
//
// Observed with opencode 1.18.32 (throwaway HOME, free model, pty + terminal emulator): a busy TUI shows `esc interrupt`
// in its footer and an idle one does not; a permission dialog shows `Permission required` with `Allow once`; the footer
// line `Build · <model>` / `Plan · <model>` names the active agent (Tab cycles them).

/// What the visible screen of an opencode TUI says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Screen {
    pub busy: bool,
    /// The shell command / file the open permission dialog asks about, when one is open.
    pub permission: Option<String>,
    /// "build" or "plan" (lower case), read from the `Build ·` / `Plan ·` footer line.
    pub agent: Option<String>,
}

pub fn parse_screen(lines: &[String]) -> Screen {
    let mut out = Screen::default();
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim_matches(|c: char| c.is_whitespace() || c == '┃' || c == '╹');
        if t.contains("esc interrupt") {
            out.busy = true;
        }
        if out.permission.is_none() && t.contains("Permission required") {
            // The request is the first line that starts with `$`, `→` or a path after the dialog's title.
            let target = lines[i + 1..]
                .iter()
                .map(|l| l.trim_matches(|c: char| c.is_whitespace() || c == '┃'))
                .find(|l| l.starts_with('$') || l.starts_with('/') || l.starts_with('→'))
                .unwrap_or("")
                .to_string();
            out.permission = Some(target);
        }
        // `Build · Big Pickle OpenCode` (prompt box) or `Build · Big Pickle · 7.3s` (reply footer): the agent is the first word.
        for (word, name) in [("Build · ", "build"), ("Plan · ", "plan")] {
            if t.starts_with(word) {
                out.agent = Some(name.to_string());
            }
        }
    }
    out
}

/// An opencode TUI process seen on a terminal (matched by its tty session leader).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terminal {
    pub session_id: Option<String>,
}

const SUBCOMMANDS: [&str; 22] = [
    "completion", "acp", "mcp", "run", "debug", "providers", "auth", "agent", "upgrade", "uninstall", "serve", "web", "models",
    "stats", "export", "import", "github", "pr", "session", "plugin", "plug", "db",
];

/// The id a TUI was started with (`--session <id>` / `-s <id>` / `--session=<id>`); `--continue` names none.
pub fn argv_session_id(argv: &[&str]) -> Option<String> {
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        if let Some(v) = a.strip_prefix("--session=") {
            return Some(v.to_string());
        }
        if *a == "--session" || *a == "-s" {
            return it.next().map(|v| v.to_string());
        }
    }
    None
}

/// True when `argv` (after the program) starts the interactive TUI rather than a subcommand.
pub fn is_tui_argv(argv: &[&str]) -> bool {
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        if a.starts_with('-') {
            // Options that take a value; a value is never a subcommand.
            if ["-m", "--model", "-s", "--session", "--agent", "--prompt", "--server", "--port", "--hostname", "--log-level", "--cors", "--mdns-domain"].contains(a) {
                it.next();
            }
            continue;
        }
        return !SUBCOMMANDS.contains(a);
    }
    true
}

/// The one session of `candidates` (id, directory, created ms) that a TUI started at `started_s` in `cwd` must own: created
/// after it started, in its folder, claimed by no other TUI. `None` when there is none or more than one, and also when a
/// second unresolved TUI shares the folder: two tabs cannot both own the one new session, and a guess would restore the
/// wrong conversation into the wrong tab.
pub fn attribute_session(sessions: &[OpencodeSession], cwd: &str, started_s: u64, claimed: &[String], rivals: usize) -> Option<String> {
    if rivals > 0 {
        return None;
    }
    let mut hit = sessions.iter().filter(|s| {
        s.directory == cwd && s.created_ms.is_some_and(|c| c / 1000 + 2 >= started_s as i64) && !claimed.contains(&s.id)
    });
    let first = hit.next()?;
    hit.next().is_none().then(|| first.id.clone())
}

/// The opencode TUI on the terminal whose session leader is `leader`, if any, with its session id when it can be known.
pub fn terminal(leader: i32) -> Option<Terminal> {
    use std::collections::HashMap;
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    type Snapshot = Option<(Instant, HashMap<i32, Terminal>)>;
    static SNAPSHOT: Mutex<Snapshot> = Mutex::new(None);
    let mut snapshot = SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, terminals)) = &*snapshot {
        if at.elapsed() < std::time::Duration::from_secs(2) {
            return terminals.get(&leader).cloned();
        }
    }
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    // The kernel's 16-character process name is `opencode` when it was started by name, but the first 16 characters of the
    // PATH when started by an absolute path (what the New agent sheet types once the daemon has probed the binary), so a name
    // that starts with `/` is a candidate too; the argv check below decides.
    let pids: Vec<_> = system
        .processes()
        .values()
        .filter(|p| p.name().to_str().is_some_and(|n| n == "opencode" || n.starts_with('/')))
        .map(|p| p.pid())
        .collect();
    if pids.is_empty() {
        *snapshot = Some((Instant::now(), HashMap::new()));
        return None;
    }
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&pids),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always).with_cwd(UpdateKind::Always),
    );
    struct Seen {
        sid: i32,
        cwd: String,
        started: u64,
        id: Option<String>,
    }
    let mut seen: Vec<Seen> = Vec::new();
    for pid in pids {
        let Some(p) = system.process(pid) else { continue };
        let Ok(pv) = i32::try_from(pid.as_u32()) else { continue };
        let sid = unsafe { libc::getsid(pv) };
        let argv: Vec<&str> = p.cmd().iter().skip(1).filter_map(|a| a.to_str()).collect();
            let program = p.cmd().first().and_then(|a| a.to_str()).unwrap_or("");
        if sid <= 0 || program.rsplit('/').next() != Some("opencode") || !is_tui_argv(&argv) {
            continue;
        }
        seen.push(Seen {
            sid,
            cwd: p.cwd().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default(),
            started: p.start_time(),
            id: argv_session_id(&argv),
        });
    }
    // Once a TUI was attributed a conversation the answer sticks for that process: a later session of the same folder must
    // not take it away (and must not be mistaken for the first one's).
    static STICKY: Mutex<Option<HashMap<(i32, u64), String>>> = Mutex::new(None);
    let mut sticky_guard = STICKY.lock().unwrap_or_else(|e| e.into_inner());
    let sticky = sticky_guard.get_or_insert_with(HashMap::new);
    sticky.retain(|k, _| seen.iter().any(|s| (s.sid, s.started) == *k));
    let claimed: Vec<String> = seen.iter().filter_map(|s| s.id.clone()).chain(sticky.values().cloned()).collect();
    let mut sessions: Option<Vec<OpencodeSession>> = None;
    let mut terminals = HashMap::new();
    for s in &seen {
        let mut id = s.id.clone().or_else(|| sticky.get(&(s.sid, s.started)).cloned());
        if id.is_none() && !s.cwd.is_empty() {
            let rivals = seen.iter().filter(|o| o.id.is_none() && o.cwd == s.cwd && !std::ptr::eq(*o, s)).count();
            let list = sessions.get_or_insert_with(list_sessions);
            id = attribute_session(list, &s.cwd, s.started, &claimed, rivals);
            if let Some(found) = &id {
                sticky.insert((s.sid, s.started), found.clone());
            }
        }
        let e = terminals.entry(s.sid).or_insert(Terminal { session_id: None });
        if id.is_some() {
            e.session_id = id;
        }
    }
    let result = terminals.get(&leader).cloned();
    *snapshot = Some((Instant::now(), terminals));
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A slow opencode (a stuck service answers after ~20 s) must cost a caller at most `wait`, keep the last good answer,
    /// and be picked up by a later call once it finishes.
    #[test]
    fn a_slow_opencode_never_holds_a_caller_longer_than_the_wait_and_the_last_good_answer_is_kept() {
        static R: OnceLock<Refresher<Vec<u32>>> = OnceLock::new();
        let r = R.get_or_init(|| Refresher::new(vec![]));
        let wait = Duration::from_millis(200);
        // First refresh is quick: the caller gets it at once.
        let t = Instant::now();
        assert_eq!(r.get(Duration::from_secs(5), |_| (vec![1], Duration::ZERO)), vec![1]);
        assert!(t.elapsed() < Duration::from_secs(2));
        // The next refresh takes 1.5 s: the caller is back after `wait` with the last good list.
        let t = Instant::now();
        let got = r.get(wait, |prev| { std::thread::sleep(Duration::from_millis(1500)); let mut v = prev; v.push(2); (v, Duration::from_secs(60)) });
        assert_eq!(got, vec![1], "the stale list is served while the refresh runs");
        assert!(t.elapsed() < Duration::from_millis(100), "a refreshed-before value is served at once, waited {:?}", t.elapsed());
        // Before any answer exists a caller waits, but no longer than `wait`.
        static FIRST: OnceLock<Refresher<Vec<u32>>> = OnceLock::new();
        let t = Instant::now();
        let none = FIRST.get_or_init(|| Refresher::new(vec![])).get(wait, |_| { std::thread::sleep(Duration::from_millis(1500)); (vec![9], Duration::from_secs(60)) });
        assert!(none.is_empty() && t.elapsed() >= wait && t.elapsed() < Duration::from_millis(1000), "{none:?} {:?}", t.elapsed());
        // A caller arriving meanwhile does not start a second refresh and is not held either.
        let t = Instant::now();
        assert_eq!(r.get(wait, |_| panic!("a second refresh must not start")), vec![1]);
        assert!(t.elapsed() < Duration::from_millis(1000));
        // Once the slow refresh is done, its answer is served from the cache.
        std::thread::sleep(Duration::from_millis(1600));
        assert_eq!(r.get(wait, |_| panic!("fresh: no refresh")), vec![1, 2]);
    }

    #[test]
    fn an_opencode_call_that_outlives_its_limit_is_killed() {
        let t = Instant::now();
        let e = output_capped(Command::new("/bin/sleep").arg("30"), Duration::from_millis(300)).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(5));
        let ok = output_capped(Command::new("/bin/echo").arg("hi"), Duration::from_secs(5)).unwrap();
        assert_eq!(String::from_utf8_lossy(&ok.stdout).trim(), "hi");
    }

    #[test]
    fn a_failed_resolution_is_retried_but_a_working_one_is_not() {
        // The bug this guards: as a plain `OnceLock`, the FIRST probe was final.
        // Muya is normally already running when opencode gets installed, and
        // opencode itself runs `brew upgrade opencode` on startup — which unlinks
        // and relinks the binary we probe. One unlucky moment and the process was
        // stuck reporting "no opencode" until the app was restarted.
        let failed_long_ago = Resolved {
            bin: FALLBACK_BIN.to_string(),
            working: false,
            at: Instant::now() - RESOLVE_RETRY - Duration::from_secs(1),
        };
        assert!(
            !still_usable(&failed_long_ago),
            "a stale failure must be retried"
        );

        let failed_just_now = Resolved {
            bin: FALLBACK_BIN.to_string(),
            working: false,
            at: Instant::now(),
        };
        assert!(
            still_usable(&failed_just_now),
            "a fresh failure must be reused — the session list polls every few \
             seconds and must not shell out on every tick"
        );

        // A failure that named a real path is still a failure: it did not answer
        // the probe, so it must expire like any other.
        let found_but_unusable = Resolved {
            bin: "/opt/homebrew/bin/opencode".to_string(),
            working: false,
            at: Instant::now() - RESOLVE_RETRY - Duration::from_secs(1),
        };
        assert!(!still_usable(&found_but_unusable));

        let working_old = Resolved {
            bin: "/opt/homebrew/bin/opencode".to_string(),
            working: true,
            at: Instant::now() - Duration::from_secs(60 * 60 * 24),
        };
        assert!(
            still_usable(&working_old),
            "a working binary must not expire"
        );
    }

    #[test]
    fn commands_use_opencode_flags_not_claude_ones() {
        // The auto-approve flag differs between the two CLIs; passing Claude's to
        // opencode would be rejected outright.
        assert_eq!(open_command_with(false), "opencode --auto");
        assert_eq!(open_command_with(true), "opencode --standalone --auto");
        assert!(!open_command_with(true).contains("dangerously"));
        assert_eq!(resume_command_with("ses_abc", true), "opencode --session ses_abc --standalone --auto");
        assert_eq!(tui_command("'/o/opencode'", Some("'s'"), true, ""), "'/o/opencode' --session 's' --standalone");
        assert_eq!(tui_command("opencode", None, false, " --agent plan"), "opencode --agent plan");
        // Resume is --session, not --resume.
        assert_eq!(
            resume_command_with("ses_abc", false),
            "opencode --session ses_abc --auto"
        );
    }

    /// LIVE check against the opencode actually installed on this machine.
    ///
    /// `#[ignore]` because it shells out to a real CLI that most machines will not
    /// have — run it deliberately with:
    ///     cargo test --lib opencode::tests::live -- --ignored --nocapture
    /// Everything else in this module works from captured fixtures; this is the one
    /// that proves the fixtures still describe reality.
    #[test]
    #[ignore = "requires opencode installed"]
    fn live_opencode_resolves_and_lists_sessions() {
        let bin = opencode_bin();
        println!("resolved binary: {bin}");
        assert!(
            supports_session_list(&bin),
            "resolver returned {bin}, which cannot answer 'session list --format json'"
        );

        let sessions = list_sessions();
        println!("parsed {} session(s)", sessions.len());
        for s in &sessions {
            println!(
                "  id={} title={:?} created_at={:?} dir={:?}",
                s.id, s.title, s.created_at, s.directory
            );
            // A row with no id would have been dropped; one with no timestamp sorts
            // last and looks broken in the list. Both are worth knowing about.
            assert!(!s.id.is_empty());
        }
    }

    /// LIVE check that opencode rows actually SURVIVE the merge into the session
    /// list the app and the MCP broker read (`agents::list_agent_sessions_sync`).
    ///
    /// The test above proves `list_sessions()` works in isolation. That is not the
    /// same claim: a row can parse perfectly and still be dropped a layer up by a
    /// status filter, an id rule, or a merge that was never wired. This one fails
    /// if the merge stops happening — which is the failure a user actually sees
    /// (an opencode session running, but absent from Sessions and from
    /// `list_sessions`).
    #[test]
    #[ignore = "requires opencode and claude installed"]
    fn live_opencode_rows_reach_the_merged_session_list() {
        let direct = list_sessions();
        if direct.is_empty() {
            println!("no opencode sessions on this machine — nothing to merge");
            return;
        }
        let merged = crate::agents::list_agent_sessions_sync(Some(true))
            .expect("list_agent_sessions_sync failed");
        println!(
            "opencode: {} row(s), merged list: {} row(s)",
            direct.len(),
            merged.len()
        );
        for s in &direct {
            assert!(
                merged.iter().any(|m| m.id == s.id),
                "opencode session {} ({:?}) is missing from the merged list — \
                 it parses but never reaches the app",
                s.id,
                s.title
            );
        }
    }

    /// The session list is polled every few seconds and one `opencode session list`
    /// costs ~0.5 s of CPU — repeated calls inside the TTL must reuse the first run.
    #[test]
    #[ignore = "requires opencode installed"]
    fn live_session_list_is_cached_between_polls() {
        let t = Instant::now();
        let first = list_sessions();
        let cold = t.elapsed();
        let t = Instant::now();
        for _ in 0..10 {
            assert_eq!(list_sessions(), first);
        }
        let warm = t.elapsed();
        println!("cold {cold:?}, 10 cached calls {warm:?}");
        assert!(
            warm < std::time::Duration::from_millis(20),
            "cached calls must not spawn opencode: {warm:?}"
        );
    }

    #[test]
    fn parses_the_real_output_of_opencode_1_18_32() {
        // Captured verbatim from `opencode session list --format json` on a real
        // install. Everything above this test was written before opencode was
        // available, against an unpublished schema — this is the check that the
        // guesses actually match the CLI.
        let json = r#"[
          {
            "id": "ses_f310ec032ffeOzEdsT4uJrZ7VU",
            "title": "Türkçe selamlaşma",
            "updated": 1790178325280,
            "created": 1790178312141,
            "projectId": "89a031fbe0ec7f81a9e103101baa616454f09098",
            "directory": "/Users/someone/Documents/project"
          }
        ]"#;
        let s = parse_sessions(json.as_bytes());
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].id, "ses_f310ec032ffeOzEdsT4uJrZ7VU");
        assert_eq!(s[0].title, "Türkçe selamlaşma");
        // `updated` is a bare number here, not the nested object the fallback also
        // accepts — both shapes must work.
        assert_eq!(s[0].created_at, "1790178325280");
        assert_eq!(s[0].directory, "/Users/someone/Documents/project");
    }

    #[test]
    fn parses_a_plain_array_of_sessions() {
        let json = br#"[
            {"id":"ses_1","title":"refactor auth","time":{"updated":1750000000000}},
            {"id":"ses_2","title":"fix tests","time":{"updated":1740000000000}}
        ]"#;
        let s = parse_sessions(json);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].id, "ses_1");
        assert_eq!(s[0].title, "refactor auth");
        assert_eq!(s[0].created_at, "1750000000000");
    }

    #[test]
    fn tolerates_the_field_spellings_we_could_not_verify() {
        // The schema is unpublished and opencode was not installed when this was
        // written, so the parser accepts the plausible spellings rather than
        // pretending one guess is the contract.
        let json =
            br#"{"sessions":[{"sessionID":"ses_9","name":"wrapped","created":1700000000000}]}"#;
        let s = parse_sessions(json);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].id, "ses_9");
        assert_eq!(s[0].title, "wrapped");
        assert_eq!(s[0].created_at, "1700000000000");
    }

    #[test]
    fn a_bad_entry_costs_one_row_never_the_whole_list() {
        // This list is merged with the Claude one. An entry we cannot read must not
        // take the others — or worse, the Claude sessions — down with it.
        let json = br#"[{"nope":1},{"id":"","title":"empty id"},{"id":"ses_ok","title":"fine"}]"#;
        let s = parse_sessions(json);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].id, "ses_ok");
    }

    #[test]
    fn unusable_json_yields_an_empty_list_not_a_panic() {
        assert!(parse_sessions(b"not json at all").is_empty());
        assert!(parse_sessions(b"").is_empty());
        assert!(parse_sessions(b"{}").is_empty());
        // A title is optional — a session with only an id is still listable.
        let s = parse_sessions(br#"[{"id":"ses_x"}]"#);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].title, "");
        assert_eq!(s[0].created_at, "");
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;

    fn lines(t: &str) -> Vec<String> {
        t.lines().map(str::to_string).collect()
    }

    // Captured from opencode 1.18.32 in a pty (probe, 2026-12-13).
    const BUSY: &str = "  ┃\n  ┃  Write an essay.\n  ┃\n     ⠇ Thinking\n     ▣  Build · Big Pickle\n  ┃  Build · Big Pickle OpenCode\n  ╹▀▀▀▀\n   ⬝⬝⬝■■■■■  esc interrupt        tab agents  ctrl+p commands";
    const IDLE: &str = "  ┃  Reply with the single word OK.\n     OK\n     ▣  Build · Big Pickle · 7.3s\n  ┃  Build · Big Pickle OpenCode\n  ╹▀▀▀▀\n   /private/tmp/w        8.2K (4%)  ctrl+p commands";
    const PERM: &str = "  ┃  △ Permission required\n  ┃    # Shell command\n  ┃\n  ┃  $ echo hello\n  ┃\n  ┃   Allow once   Allow always   Reject     ctrl+f fullscreen  ⇆ select  enter confirm";

    #[test]
    fn busy_means_esc_interrupt_in_the_footer_and_idle_does_not() {
        assert!(parse_screen(&lines(BUSY)).busy);
        let idle = parse_screen(&lines(IDLE));
        assert!(!idle.busy && idle.permission.is_none());
        assert_eq!(idle.agent.as_deref(), Some("build"));
    }

    #[test]
    fn the_permission_dialog_is_found_with_its_command() {
        assert_eq!(parse_screen(&lines(PERM)).permission.as_deref(), Some("$ echo hello"));
        assert!(parse_screen(&lines(BUSY)).permission.is_none());
    }

    #[test]
    fn the_plan_agent_is_read_from_the_footer() {
        let t = "  ┃  Plan · Big Pickle OpenCode\n  ╹▀▀▀";
        assert_eq!(parse_screen(&lines(t)).agent.as_deref(), Some("plan"));
        assert_eq!(parse_screen(&lines("  ┃  hello Build · not at the start")).agent, None);
    }

    #[test]
    fn only_the_interactive_tui_counts() {
        assert!(is_tui_argv(&[]));
        assert!(is_tui_argv(&["-m", "opencode/big-pickle", "--prompt", "run"]));
        assert!(is_tui_argv(&["--session", "ses_1", "/some/project"]));
        for sub in ["run", "serve", "mcp", "session", "web", "acp"] {
            assert!(!is_tui_argv(&[sub]), "{sub}");
        }
        assert!(!is_tui_argv(&["--print-logs", "run", "hi"]));
    }

    #[test]
    fn standalone_and_server_flags_keep_the_tui_recognised() {
        assert!(is_tui_argv(&["--standalone"]));
        assert!(is_tui_argv(&["--session", "ses_1", "--standalone", "--auto"]));
        assert!(is_tui_argv(&["--standalone", "/some/project"]));
        // `--server <url>` takes a value: it is never mistaken for a subcommand ("serve"/"run" as the value) or a project.
        assert!(is_tui_argv(&["--server", "http://127.0.0.1:4096"]));
        assert!(!is_tui_argv(&["--server", "http://x", "run", "hi"]));
        assert!(!is_tui_argv(&["--standalone", "serve"]));
        assert_eq!(argv_session_id(&["--session", "ses_a", "--standalone"]).as_deref(), Some("ses_a"));
        assert_eq!(argv_session_id(&["--standalone", "-s", "ses_b", "--auto"]).as_deref(), Some("ses_b"));
        assert_eq!(argv_session_id(&["--standalone"]), None);
    }

    #[test]
    fn session_list_uses_a_private_server_only_where_supported() {
        assert_eq!(session_list_args(false), ["session", "list", "--format", "json"], "opencode 1.x: exactly today's call");
        assert_eq!(session_list_args(true), ["session", "list", "--standalone", "--format", "json"]);
    }

    #[test]
    fn help_text_decides_standalone_support() {
        let v2 = "Options:\n  --standalone            Run with a private server instead of the background service\n  --print-logs   Print logs (server logs require --standalone)\n";
        assert!(help_lists_standalone(v2));
        assert!(help_lists_standalone("  -h, --help\n  --standalone, -x  foo"));
        assert!(!help_lists_standalone("Options:\n  --session  id\n  --auto\n"), "opencode 1.x: no such flag");
        assert!(!help_lists_standalone("  --standalone-mode  x\n"), "a longer flag name is not the flag");
        assert!(!help_lists_standalone(""));
    }

    #[test]
    fn argv_names_a_session_only_when_it_does() {
        assert_eq!(argv_session_id(&["--session", "ses_a", "--auto"]).as_deref(), Some("ses_a"));
        assert_eq!(argv_session_id(&["-s", "ses_b"]).as_deref(), Some("ses_b"));
        assert_eq!(argv_session_id(&["--session=ses_c"]).as_deref(), Some("ses_c"));
        assert_eq!(argv_session_id(&["--continue"]), None);
        assert_eq!(argv_session_id(&["--prompt", "--session"]).as_deref(), None);
    }

    fn sess(id: &str, dir: &str, created_ms: i64) -> OpencodeSession {
        OpencodeSession { id: id.into(), title: String::new(), created_at: String::new(), directory: dir.into(), created_ms: Some(created_ms) }
    }

    #[test]
    fn a_fresh_tui_owns_the_one_new_session_of_its_folder_and_nothing_else() {
        let list = [sess("old", "/w", 1_000_000), sess("new", "/w", 5_000_000), sess("other", "/x", 5_000_000)];
        assert_eq!(attribute_session(&list, "/w", 4000, &[], 0).as_deref(), Some("new"), "created after the start, same folder");
        assert_eq!(attribute_session(&list, "/w", 6000, &[], 0), None, "nothing new yet");
        assert_eq!(attribute_session(&list, "/w", 4000, &["new".to_string()], 0), None, "claimed by another TUI's argv");
        assert_eq!(attribute_session(&list, "/w", 4000, &[], 1), None, "a second unresolved TUI in the folder: no guessing");
        let two = [sess("a", "/w", 5_000_000), sess("b", "/w", 5_100_000)];
        assert_eq!(attribute_session(&two, "/w", 4000, &[], 0), None, "two new sessions: ambiguous");
    }

    #[test]
    fn the_standalone_probe_asks_the_binary_synchronously() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("muya-sa-probe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mk = |name: &str, help: &str| {
            let p = dir.join(name);
            std::fs::write(&p, format!("#!/bin/sh\necho '{help}'\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p.to_string_lossy().into_owned()
        };
        assert_eq!(probe_standalone(&mk("v2", "  --standalone  Run with a private server")), Some(true), "opencode 2.x lists the flag");
        assert_eq!(probe_standalone(&mk("v1", "  --session  id")), Some(false), "opencode 1.x: no flag");
        assert_eq!(probe_standalone(&dir.join("absent").to_string_lossy()), None, "not installed: unanswerable, so never cached as false");
        assert!(binary_stamp(&mk("v2b", "x")).is_some() && binary_stamp("/nonexistent/opencode").is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_real_session_list_shape_parses_with_its_created_time() {
        let json = br#"[{"id":"ses_f08c","title":"Selam!","updated":1790854182685,"created":1790854182638,"projectId":"global","directory":"/w"}]"#;
        let s = parse_sessions(json);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].created_ms, Some(1790854182638));
        assert_eq!(s[0].directory, "/w");
    }
}

#[cfg(test)]
mod resolver_tests {
    use super::*;

    #[test]
    fn a_first_time_user_with_no_sessions_gets_an_empty_answer_that_still_counts() {
        assert!(is_session_list_answer(b""), "fresh HOME: exit 0, empty stdout");
        assert!(is_session_list_answer(b"\n"));
        assert!(is_session_list_answer(b"[]"));
        assert!(is_session_list_answer(br#"[{"id":"ses_1"}]"#));
        assert!(!is_session_list_answer(b"Error: something broke"), "prose is not an answer");
        assert!(parse_sessions(b"").is_empty());
    }

    #[test]
    fn an_opencode_on_the_process_path_is_found_by_its_absolute_path() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("oc-resolve-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("opencode");
        std::fs::write(&bin, "#!/bin/sh\necho '[]'\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let found = resolve_with(Some(dir.clone().into_os_string()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(found.working, "the fixture answers `session list --format json`");
        assert_eq!(found.bin, bin.to_string_lossy());
    }
}

#[cfg(test)]
mod process_tests {
    use super::*;
    use std::os::unix::process::CommandExt;

    /// A process named `opencode` on its own tty session is found by `terminal`, with the id its argv names.
    #[test]
    fn a_running_opencode_is_found_by_its_session_even_when_started_by_absolute_path() {
        let dir = std::env::temp_dir().join(format!("oc-proc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("opencode");
        // A system binary copied elsewhere is killed for its invalid signature, so build a tiny program of our own.
        let src = dir.join("opencode.c");
        std::fs::write(&src, "#include <unistd.h>\nint main(void) { sleep(30); return 0; }\n").unwrap();
        let cc = std::process::Command::new("cc").arg("-o").arg(&bin).arg(&src).status().expect("cc is needed to build the process fixture");
        assert!(cc.success());
        // Through `env` and an absolute path, as a shell typed by the New agent sheet starts it.
        let mut child = unsafe {
            std::process::Command::new("/usr/bin/env")
                .arg(&bin)
                .arg("--prompt")
                .arg("go")
                .pre_exec(|| {
                    libc::setsid();
                    Ok(())
                })
                .spawn()
                .unwrap()
        };
        let leader = child.id() as i32;
        let found = (0..20).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(250));
            terminal(leader)
        });
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(found.is_some(), "the process named opencode, leader of its own session, was not found");
    }
}

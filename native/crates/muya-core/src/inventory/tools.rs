//! The bounded tool resolver (PRD D22, D28) and the CLI runner of the scanner. Neither calls
//! the shared Codex probe or the shared login-shell lookup of other modules; every child runs
//! in its own process group (or session) and is killed as a group when its time is up.

use super::walk::stat_sig;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub const CLI_STDOUT_CAP: usize = 4 * 1024 * 1024;
pub const SHELL_STDOUT_CAP: usize = 64 * 1024;

pub(crate) fn exited_nowait(pid: i32) -> bool {
    // SAFETY: waitid with WNOWAIT only observes our own child; the zeroed siginfo is plain data.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let r = libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT);
        r == 0 && info.si_pid != 0
    }
}

pub enum RunEnd {
    Exited(Option<i32>),
    TimedOut,
    SpawnFailed,
}

pub struct Run {
    pub end: RunEnd,
    pub stdout: Vec<u8>,
}

pub struct Spec<'a> {
    pub bin: &'a Path,
    pub args: Vec<OsString>,
    pub cwd: Option<&'a Path>,
    pub deadline: Instant,
    pub cap: usize,
    pub new_session: bool,
}

/// Run a child under a deadline. The deadline governs the read, not pipe end-of-file: the
/// reader thread is never joined, so a grandchild that keeps the pipe open cannot hold us.
pub fn run_bounded(spec: &Spec) -> Run {
    let mut cmd = Command::new(spec.bin);
    cmd.args(&spec.args);
    if let Some(cwd) = spec.cwd {
        cmd.current_dir(cwd);
    }
    // The binary's folder goes in front of PATH, as codex.rs `command()` does (PRD §2.2).
    if let Some(dir) = spec.bin.parent().filter(|p| p.is_absolute()) {
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let entries = std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&inherited));
        if let Ok(path) = std::env::join_paths(entries) {
            cmd.env("PATH", path);
        }
    }
    run_command(cmd, spec.deadline, spec.cap, spec.new_session)
}

/// The bounded run of a prepared command (arguments, environment and working folder already
/// set); stdin, stdout and stderr are set here. `codex::list_mcps` passes its own `command()`.
pub fn run_command(mut cmd: Command, deadline: Instant, cap: usize, new_session: bool) -> Run {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    if new_session {
        // SAFETY: setsid(2) is async-signal-safe and runs in the forked child before exec.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    } else {
        cmd.process_group(0);
    }
    let Ok(mut child) = cmd.spawn() else {
        return Run { end: RunEnd::SpawnFailed, stdout: Vec::new() };
    };
    let pid = child.id() as i32;
    let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let (tx, rx) = mpsc::channel::<()>();
    if let Some(mut out) = child.stdout.take() {
        let sink = buf.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            while let Ok(n) = out.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                let mut b = sink.lock().unwrap();
                let room = cap.saturating_sub(b.len());
                b.extend_from_slice(&chunk[..n.min(room)]);
            }
            let _ = tx.send(());
        });
    }
    // Exit is detected without reaping, so the pid (and its group) cannot be reused before the kill.
    let timed_out = loop {
        if exited_nowait(pid) {
            break false;
        }
        if Instant::now() >= deadline {
            break true;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    if timed_out {
        crate::schedules::kill_group(pid, libc::SIGKILL);
        let _ = child.wait();
        return Run { end: RunEnd::TimedOut, stdout: Vec::new() };
    }
    let grace = deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(300));
    let _ = rx.recv_timeout(grace);
    crate::schedules::kill_group(pid, libc::SIGKILL);
    let end = match child.wait() {
        Ok(status) => RunEnd::Exited(status.code()),
        Err(_) => RunEnd::SpawnFailed,
    };
    let stdout = buf.lock().unwrap().clone();
    Run { end, stdout }
}

pub enum CliResult {
    Ok(Vec<u8>),
    /// Spawn failure or non-zero exit.
    Failed,
    TimedOut,
}

/// How the scanner calls `mcp list --json` and `plugin list --json`; injectable for tests.
pub trait CliRunner: Send + Sync {
    fn run(&self, bin: &Path, args: &[&str], cwd: &Path) -> CliResult;
}

pub struct ProcessRunner {
    pub timeout: Duration,
}

impl CliRunner for ProcessRunner {
    fn run(&self, bin: &Path, args: &[&str], cwd: &Path) -> CliResult {
        let run = run_bounded(&Spec {
            bin,
            args: args.iter().map(OsString::from).collect(),
            cwd: Some(cwd),
            deadline: Instant::now() + self.timeout,
            cap: CLI_STDOUT_CAP,
            new_session: false,
        });
        match run.end {
            RunEnd::Exited(Some(0)) => CliResult::Ok(run.stdout),
            RunEnd::TimedOut => CliResult::TimedOut,
            _ => CliResult::Failed,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ResolverConfig {
    pub home: PathBuf,
    /// Absolute entries of the daemon's PATH.
    pub path_dirs: Vec<PathBuf>,
    pub shell: Option<PathBuf>,
    /// Folders tried after the login shell: `~/.local/bin` and the two Homebrew ones.
    pub fixed: Vec<PathBuf>,
    pub budget: Duration,
    pub step_cut: Duration,
    pub absent_life: Duration,
    pub interactive_pause: Duration,
}

impl ResolverConfig {
    pub fn with_defaults(home: PathBuf, path_dirs: Vec<PathBuf>, shell: Option<PathBuf>, fixed: Vec<PathBuf>) -> Self {
        ResolverConfig {
            home,
            path_dirs,
            shell,
            fixed,
            budget: Duration::from_secs(4),
            step_cut: Duration::from_secs(2),
            absent_life: Duration::from_secs(60),
            interactive_pause: Duration::from_secs(60),
        }
    }

    pub fn from_env(home: &Path) -> Self {
        let path_dirs = std::env::var_os("PATH")
            .as_deref()
            .into_iter()
            .flat_map(std::env::split_paths)
            .filter(|d| d.is_absolute())
            .collect();
        let shell = std::env::var_os("SHELL").filter(|s| !s.is_empty()).map(PathBuf::from);
        #[allow(unused_mut)]
        let mut fixed = vec![
            home.join(".local/bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ];
        #[cfg(feature = "test-hooks")]
        if let Some(list) = std::env::var_os("MUYA_TEST_TOOL_CANDIDATES") {
            fixed = std::env::split_paths(&list).filter(|p| !p.as_os_str().is_empty()).collect();
        }
        Self::with_defaults(home.to_path_buf(), path_dirs, shell, fixed)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Found(PathBuf),
    Absent,
    TimedOut,
}

#[derive(Clone, Debug)]
pub struct Resolution {
    pub outcome: Outcome,
    pub version: String,
}

impl Resolution {
    /// Path and stat of the binary, the fingerprint input of a CLI source.
    pub fn fingerprint(&self) -> String {
        match &self.outcome {
            Outcome::Found(p) => format!("{}|{}", p.display(), stat_sig(p)),
            Outcome::Absent => "absent".into(),
            Outcome::TimedOut => "timed-out".into(),
        }
    }
}

#[derive(Clone, Default)]
struct Memo {
    found: Option<(PathBuf, String, String)>,
    absent_until: Option<Instant>,
    interactive_until: Option<Instant>,
    rejected: Vec<(PathBuf, String)>,
}

pub struct Resolver {
    cfg: ResolverConfig,
    memo: Mutex<HashMap<String, Memo>>,
    /// Every child the resolver started, and the interactive shells among them.
    pub spawned: AtomicUsize,
    pub interactive: AtomicUsize,
}

fn version_token(out: &[u8]) -> String {
    let text = String::from_utf8_lossy(out);
    text.split_whitespace()
        .find(|w| {
            let w = w.trim_start_matches('v');
            w.chars().next().is_some_and(|c| c.is_ascii_digit()) && w.contains('.')
        })
        .map(|w| w.trim_start_matches('v'))
        .filter(|w| w.len() <= 64 && w.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_')))
        .unwrap_or("")
        .to_string()
}

impl Resolver {
    pub fn new(cfg: ResolverConfig) -> Resolver {
        Resolver { cfg, memo: Mutex::new(HashMap::new()), spawned: AtomicUsize::new(0), interactive: AtomicUsize::new(0) }
    }

    /// One process-wide resolver for callers outside a scanner (the legacy Codex call).
    pub fn shared() -> &'static Resolver {
        static SHARED: std::sync::OnceLock<Resolver> = std::sync::OnceLock::new();
        SHARED.get_or_init(|| {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
            Resolver::new(ResolverConfig::from_env(&home))
        })
    }

    /// A manual Refresh or a daemon start: forget `absent` and the interactive pause.
    pub fn refresh(&self) {
        for m in self.memo.lock().unwrap().values_mut() {
            m.absent_until = None;
            m.interactive_until = None;
        }
    }

    fn probe(&self, path: &Path, deadline: Instant) -> (Option<String>, bool) {
        self.spawned.fetch_add(1, Ordering::SeqCst);
        let run = run_bounded(&Spec {
            bin: path,
            args: vec!["--version".into()],
            cwd: None,
            deadline,
            cap: 4096,
            new_session: false,
        });
        match run.end {
            RunEnd::Exited(Some(0)) => (Some(version_token(&run.stdout)), false),
            RunEnd::TimedOut => (None, true),
            _ => (None, false),
        }
    }

    fn shell_lookup(&self, tool: &str, interactive: bool, deadline: Instant) -> (Option<PathBuf>, bool) {
        let Some(shell) = &self.cfg.shell else { return (None, false) };
        self.spawned.fetch_add(1, Ordering::SeqCst);
        if interactive {
            self.interactive.fetch_add(1, Ordering::SeqCst);
        }
        let mut args: Vec<OsString> = vec!["-l".into()];
        if interactive {
            args.push("-i".into());
        }
        args.extend(["-c".into(), "command -v \"$1\"".into(), "muya-which".into(), tool.into()]);
        let run = run_bounded(&Spec { bin: shell, args, cwd: None, deadline, cap: SHELL_STDOUT_CAP, new_session: interactive });
        match run.end {
            RunEnd::TimedOut => (None, true),
            RunEnd::Exited(Some(0)) => {
                let text = String::from_utf8_lossy(&run.stdout);
                let last = text.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("");
                let p = PathBuf::from(last);
                (p.is_absolute().then_some(p).filter(|p| p.is_file()), false)
            }
            _ => (None, false),
        }
    }

    pub fn resolve(&self, tool: &str) -> Resolution {
        let mut memo = self.memo.lock().unwrap().get(tool).cloned().unwrap_or_default();
        let now = Instant::now();
        if let Some((path, sig, version)) = &memo.found {
            if stat_sig(path) == *sig {
                return Resolution { outcome: Outcome::Found(path.clone()), version: version.clone() };
            }
            memo.found = None;
        }
        if memo.absent_until.is_some_and(|t| t > now) {
            self.store(tool, memo);
            return Resolution { outcome: Outcome::Absent, version: String::new() };
        }
        let res = self.chain(tool, &mut memo);
        self.store(tool, memo);
        res
    }

    fn store(&self, tool: &str, memo: Memo) {
        self.memo.lock().unwrap().insert(tool.to_string(), memo);
    }

    fn chain(&self, tool: &str, memo: &mut Memo) -> Resolution {
        let start = Instant::now();
        let overall = start + self.cfg.budget;
        let step = |now: Instant| (now + self.cfg.step_cut).min(overall);
        let mut cut_off = false;
        let mut rejected_known = false;
        let found = |memo: &mut Memo, path: PathBuf, version: String| {
            memo.found = Some((path.clone(), stat_sig(&path), version.clone()));
            memo.absent_until = None;
            Resolution { outcome: Outcome::Found(path), version }
        };
        let mut tried: Vec<PathBuf> = Vec::new();
        let mut try_candidate = |this: &Resolver, memo: &mut Memo, path: PathBuf, cut_off: &mut bool, rejected_known: &mut bool| -> Option<String> {
            if tried.contains(&path) || !path.is_file() {
                return None;
            }
            tried.push(path.clone());
            let sig = stat_sig(&path);
            if memo.rejected.iter().any(|(p, s)| *p == path && *s == sig) {
                *rejected_known = true;
                return None;
            }
            let now = Instant::now();
            if now >= overall {
                *cut_off = true;
                return None;
            }
            match this.probe(&path, step(now)) {
                (Some(v), _) => Some(v),
                (None, true) => {
                    *cut_off = true;
                    None
                }
                (None, false) => {
                    memo.rejected.retain(|(p, _)| *p != path);
                    memo.rejected.push((path, sig));
                    None
                }
            }
        };
        let tool_in = |d: &Path| d.join(tool);
        for dir in &self.cfg.path_dirs {
            let p = tool_in(dir);
            if let Some(v) = try_candidate(self, memo, p.clone(), &mut cut_off, &mut rejected_known) {
                return found(memo, p, v);
            }
        }
        let now = Instant::now();
        if now < overall {
            let (p, timed) = self.shell_lookup(tool, false, step(now));
            cut_off |= timed;
            if let Some(p) = p {
                if let Some(v) = try_candidate(self, memo, p.clone(), &mut cut_off, &mut rejected_known) {
                    return found(memo, p, v);
                }
            }
        } else {
            cut_off = true;
        }
        for dir in &self.cfg.fixed {
            let p = tool_in(dir);
            if let Some(v) = try_candidate(self, memo, p.clone(), &mut cut_off, &mut rejected_known) {
                return found(memo, p, v);
            }
        }
        let now = Instant::now();
        let paused = memo.interactive_until.is_some_and(|t| t > now);
        if !paused && !rejected_known && now + Duration::from_millis(50) < overall {
            let (p, timed) = self.shell_lookup(tool, true, overall);
            if timed {
                cut_off = true;
                memo.interactive_until = Some(Instant::now() + self.cfg.interactive_pause);
            }
            if let Some(p) = p {
                let sig = stat_sig(&p);
                if memo.rejected.iter().any(|(r, s)| *r == p && *s == sig) {
                    // already rejected with this stat
                } else if let Some(v) = try_candidate(self, memo, p.clone(), &mut cut_off, &mut rejected_known) {
                    return found(memo, p, v);
                }
            }
        }
        if cut_off {
            Resolution { outcome: Outcome::TimedOut, version: String::new() }
        } else {
            memo.absent_until = Some(Instant::now() + self.cfg.absent_life);
            Resolution { outcome: Outcome::Absent, version: String::new() }
        }
    }
}

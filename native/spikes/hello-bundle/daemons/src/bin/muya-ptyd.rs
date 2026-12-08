//! Stub `muya-ptyd`: accepts only `muyad` and the spike app, owns PTY sessions and refuses peers
//! inside them.
//!
//! Requests: `hello`, `sessions` (session ids it owns), `probe <socket>` (runs
//! `muyad --probe <socket>` inside a new PTY session and returns what it printed), and for AC46
//! (PRD update-keeps-sessions): `hold` (keeps `/bin/cat` on a PTY), `state` (what the running
//! image sees), `handoff <exe>` (replaces this process in place with `<exe>`, see `exec_in_place`).
//! `muya-ptyd --adopt listener=N master=N child=N` is how the new image picks up the inherited fds.

use hello_daemons::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Sessions = Arc<Mutex<Vec<i32>>>;

/// The build marker distinguishes the "old" and "new" spike bundles (their cdhashes differ).
const MARKER: &str = match option_env!("SPIKE_BUILD_MARKER") {
    Some(m) => m,
    None => "dev",
};

static LISTENER_FD: AtomicI32 = AtomicI32::new(-1);
/// The held session: PTY master fd and the child's pid (also its session id).
static HELD: Mutex<Option<(RawFd, i32)>> = Mutex::new(None);
static ADOPTED: Mutex<Option<String>> = Mutex::new(None);

unsafe extern "C" {
    fn posix_spawn_file_actions_addinherit_np(actions: *mut libc::posix_spawn_file_actions_t, fd: libc::c_int) -> libc::c_int;
    static environ: *const *mut libc::c_char;
}

fn main() {
    let started = Instant::now();
    let args: Vec<String> = std::env::args().collect();
    let sessions: Sessions = Arc::default();
    let listener = if args.iter().any(|a| a == "--adopt") {
        match adopt(&args, &sessions) {
            Ok(l) => l,
            Err(e) => {
                log("ptyd", &format!("marker={MARKER} cannot adopt inherited fds: {e}"));
                std::process::exit(1);
            }
        }
    } else {
        match listen("ptyd") {
            Ok(l) => l,
            Err(e) => {
                log("ptyd", &format!("cannot listen: {e}"));
                std::process::exit(1);
            }
        }
    };
    LISTENER_FD.store(listener.as_raw_fd(), Ordering::SeqCst);
    log(
        "ptyd",
        &format!(
            "marker={MARKER} exe={} adopted={:?} listening after {} us, team={:?}",
            own_path(),
            ADOPTED.lock().unwrap(),
            started.elapsed().as_micros(),
            own_team()
        ),
    );
    for stream in listener.incoming().flatten() {
        let sessions = sessions.clone();
        std::thread::spawn(move || handle(stream, sessions));
    }
}

/// New image after `handoff`: take over the listener and the held session without binding again.
fn adopt(args: &[String], sessions: &Sessions) -> Result<UnixListener, String> {
    let field = |k: &str| -> Result<i32, String> {
        args.iter()
            .find_map(|a| a.strip_prefix(&format!("{k}=")))
            .ok_or(format!("missing {k}="))?
            .parse()
            .map_err(|e| format!("{k}: {e}"))
    };
    let (lfd, mfd, child) = (field("listener")?, field("master")?, field("child")?);
    // The writer blocked every signal around the exec; the attr already cleared the mask, this
    // makes it explicit so launchd's SIGTERM still works.
    unsafe {
        let mut empty: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut empty);
        libc::pthread_sigmask(libc::SIG_SETMASK, &empty, std::ptr::null_mut());
    }
    for fd in [lfd, mfd] {
        if unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
            return Err(format!("fd {fd} was not inherited"));
        }
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    *HELD.lock().unwrap() = Some((mfd, child));
    sessions.lock().unwrap().push(child);
    *ADOPTED.lock().unwrap() = Some(args.join(" "));
    Ok(unsafe { UnixListener::from_raw_fd(lfd) })
}

fn handle(mut stream: UnixStream, sessions: Sessions) {
    let sids = sessions.lock().unwrap().clone();
    let checked = muya_peer::verify(&stream, &[MUYAD_ID, APP_ID], Some(&sids)).and_then(|p| match p.trust {
        muya_peer::Trust::Signed => Ok(p),
        t => Err(format!("peer pid {} is only {t:?}, not signed", p.pid)),
    });
    let peer = match checked {
        Ok(p) => p,
        Err(why) => {
            log("ptyd", &format!("refused: {why}"));
            let _ = writeln!(stream, "refused: {why}");
            return;
        }
    };
    let Ok(clone) = stream.try_clone() else { return };
    let mut reader = BufReader::new(clone);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let req = line.trim_end();
        let reply = match req.split_once(' ').unwrap_or((req, "")) {
            ("ping", _) => "pong".to_owned(),
            ("hello", _) => format!(
                r#"{{"who":"ptyd","version":"{VERSION}","marker":"{MARKER}","pid":{},"peer_pid":{},"peer_check_us":{},"peak_rss_kb":{}}}"#,
                std::process::id(),
                peer.pid,
                peer.check_us,
                peak_rss_kb()
            ),
            ("sessions", _) => format!("{:?}", sessions.lock().unwrap()),
            ("probe", target) => probe(target, &sessions),
            ("envprobe", _) => env_probe(&sessions),
            ("hold", _) => hold(&sessions),
            ("state", _) => state(&peer),
            ("handoff", exe) => {
                // Reply first: on success this connection is closed by CLOEXEC_DEFAULT.
                let _ = stream.write_all(format!("exec {exe}\n").as_bytes());
                log("ptyd", &format!("marker={MARKER} handoff to {exe}"));
                let rc = exec_in_place(exe);
                log("ptyd", &format!("handoff failed: rc={rc} ({})", std::io::Error::from_raw_os_error(rc)));
                format!("error: exec failed rc={rc} ({})", std::io::Error::from_raw_os_error(rc))
            }
            _ => "error: unknown request".to_owned(),
        };
        if stream.write_all(format!("{reply}\n").as_bytes()).is_err() {
            return;
        }
    }
}

/// D20 exec primitive: `posix_spawn(SETEXEC | CLOEXEC_DEFAULT)` with an explicit inherit list
/// (stdio, listener, PTY master), signals blocked around the call. Returns only on failure.
fn exec_in_place(exe: &str) -> i32 {
    let Some((master, child)) = *HELD.lock().unwrap() else { return libc::ENOENT };
    let listener = LISTENER_FD.load(Ordering::SeqCst);
    let argv_s = [
        exe.to_owned(),
        "--adopt".into(),
        format!("listener={listener}"),
        format!("master={master}"),
        format!("child={child}"),
        format!("from-marker={MARKER}"),
    ];
    let Ok(cexe) = std::ffi::CString::new(exe) else { return libc::EINVAL };
    let cargs: Vec<std::ffi::CString> = argv_s.iter().map(|a| std::ffi::CString::new(a.as_str()).unwrap()).collect();
    let mut argv: Vec<*mut libc::c_char> = cargs.iter().map(|c| c.as_ptr() as *mut _).collect();
    argv.push(std::ptr::null_mut());
    let mut rc = 0;
    unsafe {
        let mut all: libc::sigset_t = std::mem::zeroed();
        let mut old: libc::sigset_t = std::mem::zeroed();
        let mut empty: libc::sigset_t = std::mem::zeroed();
        libc::sigfillset(&mut all);
        libc::sigemptyset(&mut empty);
        libc::pthread_sigmask(libc::SIG_SETMASK, &all, &mut old);
        // The inherit action rejects a close-on-exec descriptor (PRD §10), so clear it first.
        for fd in [listener, master] {
            libc::fcntl(fd, libc::F_SETFD, 0);
        }
        for _attempt in 0..3 {
            rc = 0;
            let mut attr: libc::posix_spawnattr_t = std::ptr::null_mut();
            let mut fa: libc::posix_spawn_file_actions_t = std::ptr::null_mut();
            libc::posix_spawnattr_init(&mut attr);
            libc::posix_spawn_file_actions_init(&mut fa);
            libc::posix_spawnattr_setflags(
                &mut attr,
                (libc::POSIX_SPAWN_SETEXEC | libc::POSIX_SPAWN_CLOEXEC_DEFAULT | libc::POSIX_SPAWN_SETSIGMASK) as libc::c_short,
            );
            libc::posix_spawnattr_setsigmask(&mut attr, &empty);
            for fd in [0, 1, 2, listener, master] {
                let r = posix_spawn_file_actions_addinherit_np(&mut fa, fd);
                if r != 0 {
                    rc = r;
                }
            }
            if rc == 0 {
                rc = libc::posix_spawn(std::ptr::null_mut(), cexe.as_ptr(), &fa, &attr, argv.as_ptr(), environ);
            }
            libc::posix_spawn_file_actions_destroy(&mut fa);
            libc::posix_spawnattr_destroy(&mut attr);
            std::thread::sleep(Duration::from_millis(50));
        }
        for fd in [listener, master] {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        libc::pthread_sigmask(libc::SIG_SETMASK, &old, std::ptr::null_mut());
    }
    rc
}

/// Keeps `/bin/cat` as the leader of a new PTY session; the master stays open in this process.
fn hold(sessions: &Sessions) -> String {
    let mut held = HELD.lock().unwrap();
    if let Some((_, child)) = *held {
        return format!("held child={child}");
    }
    let (master, slave) = match open_pty() {
        Ok(p) => p,
        Err(e) => return format!("error: openpty: {e}"),
    };
    let mut cmd = Command::new("/bin/cat");
    cmd.stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave));
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return format!("error: spawn: {e}"),
    };
    let pid = child.id() as i32;
    drop(cmd);
    std::mem::forget(child); // reaped by pid; the image that reaps it may be a later one
    let mfd = master.into_raw_fd();
    *held = Some((mfd, pid));
    sessions.lock().unwrap().push(pid);
    format!("held child={pid}")
}

/// What this image sees: its own path and marker, the held child, and one echo through the master.
fn state(peer: &muya_peer::Peer) -> String {
    let held = *HELD.lock().unwrap();
    let (child, child_ours, echo) = match held {
        Some((m, c)) => {
            // waitpid(WNOHANG) == 0: the child exists, has not exited, and is still ours.
            let w = unsafe { libc::waitpid(c, std::ptr::null_mut(), libc::WNOHANG) };
            (c, w == 0, pty_echo(m))
        }
        None => (0, false, "no-session".to_owned()),
    };
    format!(
        r#"{{"pid":{},"marker":"{MARKER}","exe":"{}","adopted":{},"listener_fd":{},"child":{child},"child_ours":{child_ours},"pty_echo":"{echo}","peer_pid":{},"peer_trust":"{:?}"}}"#,
        std::process::id(),
        own_path(),
        ADOPTED.lock().unwrap().is_some(),
        LISTENER_FD.load(Ordering::SeqCst),
        peer.pid,
        peer.trust
    )
}

/// Writes a token to the master; `cat` echoes it back (tty echo + cat's own output).
fn pty_echo(master: RawFd) -> String {
    let token = format!("muya-echo-{}", unix_ms());
    let mut f = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(master) });
    if f.write_all(format!("{token}\n").as_bytes()).is_err() {
        return "write-failed".to_owned();
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut seen = String::new();
    let mut buf = [0u8; 1024];
    while Instant::now() < deadline {
        let mut pfd = libc::pollfd { fd: master, events: libc::POLLIN, revents: 0 };
        if unsafe { libc::poll(&mut pfd, 1, 200) } <= 0 {
            continue;
        }
        match f.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => seen.push_str(&String::from_utf8_lossy(&buf[..n])),
        }
        if seen.matches(&token).count() >= 2 {
            return "ok".to_owned();
        }
    }
    format!("missing({})", seen.matches(&token).count())
}

fn own_path() -> String {
    let mut buf = vec![0u8; 4096];
    let n = unsafe { libc::proc_pidpath(libc::getpid(), buf.as_mut_ptr().cast(), buf.len() as u32) };
    if n <= 0 {
        return "?".to_owned();
    }
    String::from_utf8_lossy(&buf[..n as usize]).into_owned()
}

/// Starts `muyad --probe <target>` as the leader of a new PTY session, like a shell would be.
fn probe(target: &str, sessions: &Sessions) -> String {
    let muyad = match std::env::current_exe() {
        Ok(p) => p.with_file_name("muyad"),
        Err(e) => return format!("error: {e}"),
    };
    let mut cmd = Command::new(muyad);
    cmd.args(["--probe", target]);
    run_in_session(cmd, sessions, 10)
}

/// S5: what a session shell sees when ptyd (a LaunchAgent) starts it — the user's login shell,
/// interactive like Terminal.app, reporting PATH and whether `claude` resolves and runs.
fn env_probe(sessions: &Sessions) -> String {
    let shell = unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() { "/bin/zsh".to_owned() } else { std::ffi::CStr::from_ptr((*pw).pw_shell).to_string_lossy().into_owned() }
    };
    let script = r#"printf '\n@@PATH=%s\n@@SHELL=%s\n@@HOME=%s\n@@LANG=%s\n@@TERM=%s\n' "$PATH" "$SHELL" "$HOME" "$LANG" "$TERM"; printf '@@CLAUDE=%s\n' "$(command -v claude)"; printf '@@VERSION=%s\n' "$(claude --version 2>&1 | head -1)"; exit"#;
    let mut cmd = Command::new(&shell);
    cmd.args(["-l", "-i", "-c", script]).env_clear().env("HOME", std::env::var("HOME").unwrap_or_default())
        .env("USER", std::env::var("USER").unwrap_or_default()).env("SHELL", &shell).env("TERM", "xterm-256color")
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
    let out = run_in_session(cmd, sessions, 20);
    // Interactive shells may print escape sequences in front of a line; find the marker anywhere.
    out.split(['\r', '\n']).filter_map(|l| l.find("@@").map(|i| &l[i + 2..])).collect::<Vec<_>>().join(" | ")
}

/// Runs `cmd` as the leader of a new PTY session and returns what it printed.
fn run_in_session(mut cmd: Command, sessions: &Sessions, timeout_s: u64) -> String {
    let (mut master, slave) = match open_pty() {
        Ok(p) => p,
        Err(e) => return format!("error: openpty: {e}"),
    };
    cmd.stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave));
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return format!("error: spawn: {e}"),
    };
    let sid = child.id() as i32; // setsid makes the child its own session leader
    sessions.lock().unwrap().push(sid);
    drop(cmd); // closes our copies of the slave so EOF/EIO arrives when the child exits
    let deadline = Instant::now() + Duration::from_secs(timeout_s);
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    while Instant::now() < deadline {
        match master.read(&mut buf) {
            Ok(0) | Err(_) => break, // EIO once the child side is closed
            Ok(n) => out.extend_from_slice(&buf[..n]),
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    sessions.lock().unwrap().retain(|s| *s != sid);
    format!("session {sid}: {}", String::from_utf8_lossy(&out).trim())
}

fn open_pty() -> std::io::Result<(std::fs::File, OwnedFd)> {
    let (mut master, mut slave) = (0, 0);
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    unsafe {
        Ok((
            std::fs::File::from_raw_fd(master),
            OwnedFd::from_raw_fd(slave),
        ))
    }
}

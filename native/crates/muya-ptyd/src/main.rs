//! `muya-ptyd [--socket <path>]` — normally started by launchd (SMAppService LaunchAgent,
//! ProcessType=Interactive, ThrottleInterval=1; Faz 0 S2).

use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixListener;

/// `muya-ptyd --exec-with-ctty <program> [args...]`: runs as the session leader the daemon just created, claims the PTY on
/// stdin as its controlling terminal and becomes the program (see `spawn_session`).
fn exec_with_ctty(args: &[String]) -> ! {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    unsafe { libc::ioctl(0, libc::TIOCSCTTY as _, 0) };
    let argv: Vec<CString> = args.iter().filter_map(|a| CString::new(a.as_bytes()).ok()).collect();
    if argv.is_empty() {
        std::process::exit(127);
    }
    let mut p: Vec<*const libc::c_char> = argv.iter().map(|c| c.as_ptr()).collect();
    p.push(std::ptr::null());
    unsafe { libc::execvp(p[0], p.as_ptr()) };
    let e = std::io::Error::last_os_error();
    eprintln!("muya-ptyd: exec {}: {e}", args[0]);
    std::process::exit(if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 });
}

/// Present exactly in the builds that read "no Team ID" as unsigned, so scripts/check-no-test-hooks.sh refuses to ship one.
#[cfg(any(debug_assertions, feature = "test-hooks"))]
#[used]
static UNSIGNED_HANDOFF_MARKER: [u8; 26] = *b"MUYA_TEST_UNSIGNED_HANDOFF";

fn handoff_probe() -> ! {
    println!("{}", muya_ptyd::handoff::probe_line());
    std::process::exit(0);
}

/// Runs as a child of the old image so an unreadable blob is found while the old image can still serve (D3).
fn handoff_verify(fd: Option<&String>) -> ! {
    let Some(fd) = fd.and_then(|f| f.parse::<i32>().ok()) else {
        eprintln!("muya-handoff refused: usage: --handoff-verify <fd>");
        std::process::exit(2);
    };
    match muya_ptyd::handoff::read_fd(fd) {
        Ok(blob) => {
            println!("{}", muya_ptyd::handoff::verify_line(&blob, muya_peer::own_cdhash()));
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("muya-handoff refused: {e}");
            std::process::exit(3);
        }
    }
}

/// Fails closed: a blob not written by this very pid, or naming another cdhash, means this is not the image the old
/// one validated, and serving its sessions would hand them to unverified code.
fn resume_handoff(fd: Option<&String>) -> (std::sync::Arc<muya_ptyd::Daemon>, UnixListener, std::path::PathBuf) {
    let fail = |code: i32, why: String| -> ! {
        eprintln!("muya-ptyd: resume-handoff refused: {why}");
        std::process::exit(code);
    };
    let Some(fd) = fd.and_then(|f| f.parse::<i32>().ok()) else { fail(2, "usage: --resume-handoff <fd>".into()) };
    let blob = match muya_ptyd::handoff::read_fd(fd) {
        Ok(b) => b,
        Err(e) => fail(3, e),
    };
    if blob.writer_pid != std::process::id() as i32 {
        fail(4, format!("blob written by pid {}, this is pid {}", blob.writer_pid, std::process::id()));
    }
    let own = muya_peer::own_cdhash();
    if blob.cdhash.is_some_and(|expected| own != Some(expected)) {
        fail(5, "this image's cdhash is not the one the old image validated".into());
    }
    // D11: a missing Team ID may mean a signing-API error, so only a build that never ships resumes an unpinned blob.
    #[cfg(not(any(debug_assertions, feature = "test-hooks")))]
    if blob.cdhash.is_none() || muya_peer::own_team().is_none() {
        fail(5, "a release image resumes only a pinned blob, with its own Team ID readable".into());
    }
    #[cfg(any(debug_assertions, feature = "test-hooks"))]
    if blob.cdhash.is_none() && muya_peer::own_team().is_some() {
        fail(5, "the blob pins no cdhash".into());
    }
    unsafe { libc::close(fd) };
    #[cfg(feature = "test-hooks")]
    if std::env::var_os("MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC").is_some() {
        fail(70, "MUYA_TEST_HANDOFF_CRASH_AFTER_EXEC".into());
    }
    muya_ptyd::handoff::unblock_signals();
    let build = muya_proto::build_id(env!("CARGO_PKG_VERSION"), option_env!("MUYA_PRODUCT_VERSION"));
    let daemon = match muya_ptyd::Daemon::resume(&blob, &build) {
        Ok(d) => d,
        Err(e) => fail(6, e.to_string()),
    };
    eprintln!("muya-ptyd: resumed {} sessions from pid {} (build {} -> {build})", blob.sessions.len(), blob.writer_pid, blob.build);
    let listener = unsafe { UnixListener::from_raw_fd(blob.listener_fd) };
    (daemon, listener, std::path::PathBuf::from(blob.socket_path))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // D17 guard; not for --exec-with-ctty, which creates nothing and runs with the session's own HOME.
    #[cfg(feature = "e2e")]
    if args.get(1).map(String::as_str) != Some("--exec-with-ctty") {
        muya_peer::refuse_real_home("muya-ptyd");
    }
    // These argv shapes are frozen: an old image runs them on whatever newer binary sits at its path (PRD §4).
    match args.get(1).map(String::as_str) {
        Some("--exec-with-ctty") => exec_with_ctty(&args[2..]),
        Some("--handoff-probe") => handoff_probe(),
        Some("--handoff-verify") => handoff_verify(args.get(2)),
        _ => {}
    }
    let (daemon, listener, path) = if args.get(1).map(String::as_str) == Some("--resume-handoff") {
        resume_handoff(args.get(2))
    } else {
        let (listener, path) = bind(&args);
        let daemon = muya_ptyd::Daemon::new(&muya_proto::build_id(env!("CARGO_PKG_VERSION"), option_env!("MUYA_PRODUCT_VERSION")));
        daemon.set_listener(listener.as_raw_fd(), &path.to_string_lossy());
        (daemon, listener, path)
    };
    #[cfg(feature = "test-hooks")]
    if let Some(ms) = std::env::var("MUYA_TEST_HANDOFF_PAUSE_MS").ok().and_then(|v| v.parse().ok()) {
        daemon.set_handoff_hooks(muya_ptyd::HandoffHooks { pause: std::time::Duration::from_millis(ms), ..Default::default() });
    }
    // Tests start ptyd as a child; if the test process dies without cleaning up, ptyd must not
    // linger as an orphan with live sessions (launchd-started ptyd never sets this).
    if std::env::var_os("MUYA_PTYD_EXIT_WITH_PARENT").is_some() {
        let parent = unsafe { libc::getppid() };
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(200));
            if unsafe { libc::getppid() } != parent {
                std::process::exit(0);
            }
        });
    }
    // After an `Upgrade` the new binary must run: exit and let launchd (or the test supervisor) start it.
    // A short pause lets the reply reach muyad first.
    let own_socket = path.clone();
    daemon.set_on_upgrade(move || {
        let socket = own_socket.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            let _ = std::fs::remove_file(&socket);
            std::process::exit(0);
        });
    });
    if muya_peer::own_team().is_none() {
        eprintln!("muya-ptyd: unsigned build — accepting same-user peers (development only)");
    }
    for stream in listener.incoming().flatten() {
        let sids = daemon.session_sids();
        match muya_peer::verify(
            &stream,
            &[muya_peer::MUYAD_ID, muya_peer::MUYACTL_ID],
            Some(&sids),
        ) {
            Ok(_) => {
                let d = daemon.clone();
                std::thread::spawn(move || d.serve(stream));
            }
            Err(why) => {
                let frame = muya_proto::Frame::Control(muya_proto::Control::Error {
                    code: muya_proto::ErrorCode::Refused,
                    message: why,
                    detail: None,
                });
                let mut s = stream;
                let _ = std::io::Write::write_all(&mut s, &frame.encode());
            }
        }
    }
}

fn bind(args: &[String]) -> (UnixListener, std::path::PathBuf) {
    let path = match args
        .iter()
        .position(|a| a == "--socket")
        .and_then(|i| args.get(i + 1))
    {
        Some(p) => std::path::PathBuf::from(p),
        None => match muya_peer::socket_dir() {
            Ok(d) => d.join("ptyd.sock"),
            Err(e) => {
                eprintln!("muya-ptyd: socket dir: {e}");
                std::process::exit(1);
            }
        },
    };
    if let Ok(meta) = std::fs::symlink_metadata(&path) {
        if !meta.file_type().is_socket() {
            eprintln!("muya-ptyd: {} exists and is not a socket", path.display());
            std::process::exit(1);
        }
        let _ = std::fs::remove_file(&path);
    }
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("muya-ptyd: bind {}: {e}", path.display());
            std::process::exit(1);
        }
    };
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    unsafe { libc::fcntl(listener.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    (listener, path)
}

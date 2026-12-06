//! AC9: pins on every build host the macOS exec semantics the handoff relies on, so an OS change fails here first
//! (200 self-replacements with the D20 primitive while 8 threads run, one blocked in waitid).

use std::ffi::CString;
use std::os::fd::RawFd;
use std::time::{Duration, Instant};

const ITERATIONS: u32 = 200;
const CANARY_FD: RawFd = 200;

fn env_i(k: &str) -> Option<i64> {
    std::env::var(k).ok()?.parse().ok()
}

#[test]
fn os_exec_semantics() {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["os_exec_semantics_chain", "--exact", "--ignored", "--nocapture", "--test-threads=1"])
        .env("MUYA_OSX_ITER", "0")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert!(text.contains(&format!("OS_EXEC_OK iterations={ITERATIONS} status=7")), "{text}");
}

/// One link of the chain; only runs inside `os_exec_semantics`.
#[test]
#[ignore]
fn os_exec_semantics_chain() {
    let Some(iter) = env_i("MUYA_OSX_ITER") else { return };
    muya_ptyd::handoff::unblock_signals();
    let me = std::process::id() as i64;
    let (master, shm, child) = if iter == 0 {
        setup()
    } else {
        assert_eq!(env_i("MUYA_OSX_PID"), Some(me), "iteration {iter}: pid changed");
        // The canary of the previous image was outside the inherit list: closed by CLOEXEC_DEFAULT.
        assert_eq!(unsafe { libc::fcntl(CANARY_FD, libc::F_GETFD) }, -1, "iteration {iter}: unlisted descriptor survived");
        let (m, s, c) = (env_i("MUYA_OSX_MASTER").unwrap() as RawFd, env_i("MUYA_OSX_SHM").unwrap() as RawFd, env_i("MUYA_OSX_CHILD").unwrap() as i32);
        assert_eq!(read_shm(s), format!("shm-{me}"), "iteration {iter}: shared memory");
        (m, s, c)
    };
    talk(master, &format!("ping{iter}"));
    if iter as u32 == ITERATIONS {
        write_all(master, b"quit\n");
        let mut st = 0;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let r = unsafe { libc::waitpid(child, &mut st, libc::WNOHANG) };
            if r == child {
                break;
            }
            assert!(r == 0 && Instant::now() < deadline, "waitpid on the child: {r}");
            std::thread::sleep(Duration::from_millis(10));
        }
        println!("OS_EXEC_OK iterations={ITERATIONS} status={}", libc::WEXITSTATUS(st));
        return;
    }
    // 7 busy threads and one blocked in waitid on the PTY child: the image is replaced while all of them run.
    for _ in 0..7 {
        std::thread::spawn(|| loop {
            std::thread::sleep(Duration::from_micros(200));
        });
    }
    std::thread::spawn(move || {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        unsafe { libc::waitid(libc::P_PID, child as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) };
    });
    std::thread::sleep(Duration::from_millis(2));
    let canary = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
    assert_eq!(unsafe { libc::fcntl(canary, libc::F_DUPFD_CLOEXEC, CANARY_FD) }, CANARY_FD);
    unsafe {
        std::env::set_var("MUYA_OSX_ITER", (iter + 1).to_string());
        std::env::set_var("MUYA_OSX_PID", me.to_string());
        std::env::set_var("MUYA_OSX_MASTER", master.to_string());
        std::env::set_var("MUYA_OSX_SHM", shm.to_string());
        std::env::set_var("MUYA_OSX_CHILD", child.to_string());
    }
    let exe = CString::new(std::env::current_exe().unwrap().to_string_lossy().as_bytes()).unwrap();
    let argv: Vec<CString> = std::env::args().map(|a| CString::new(a).unwrap()).collect();
    let rc = muya_ptyd::handoff::exec_in_place(&exe, &argv, &[0, 1, 2, master, shm]);
    panic!("iteration {iter}: exec failed: {}", std::io::Error::from_raw_os_error(rc));
}

/// PTY with a child that echoes lines until `quit` (exit 7); a shared-memory object holding `shm-<pid>`, unlinked.
fn setup() -> (RawFd, RawFd, i32) {
    let (mut m, mut s) = (0, 0);
    assert_eq!(unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) }, 0);
    unsafe { libc::fcntl(m, libc::F_SETFD, libc::FD_CLOEXEC) };
    let script = c"stty -echo; while read l; do echo \"got:$l\"; [ \"$l\" = quit ] && exit 7; done";
    let argv = [c"/bin/sh".as_ptr() as *mut libc::c_char, c"-c".as_ptr() as *mut _, script.as_ptr() as *mut _, std::ptr::null_mut()];
    let mut pid = 0;
    unsafe {
        let mut attr: libc::posix_spawnattr_t = std::ptr::null_mut();
        let mut fa: libc::posix_spawn_file_actions_t = std::ptr::null_mut();
        libc::posix_spawnattr_init(&mut attr);
        libc::posix_spawn_file_actions_init(&mut fa);
        libc::posix_spawnattr_setflags(&mut attr, (0x0400 | libc::POSIX_SPAWN_CLOEXEC_DEFAULT) as libc::c_short);
        for fd in 0..3 {
            libc::posix_spawn_file_actions_adddup2(&mut fa, s, fd);
        }
        let empty: [*mut libc::c_char; 1] = [std::ptr::null_mut()];
        assert_eq!(libc::posix_spawn(&mut pid, c"/bin/sh".as_ptr(), &fa, &attr, argv.as_ptr(), empty.as_ptr()), 0);
        libc::close(s);
    }
    let shm = muya_ptyd::handoff::ShmBlob::create(format!("shm-{}", std::process::id()).as_bytes()).unwrap();
    let fd = shm.fd();
    std::mem::forget(shm);
    (m, fd, pid)
}

fn read_shm(fd: RawFd) -> String {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::fstat(fd, &mut st) }, 0, "shm fd {fd} not inherited");
    let len = st.st_size as usize;
    let p = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd, 0) };
    assert_ne!(p, libc::MAP_FAILED);
    let bytes = unsafe { std::slice::from_raw_parts(p.cast::<u8>(), len) };
    let s = String::from_utf8_lossy(bytes.split(|b| *b == 0).next().unwrap()).into_owned();
    unsafe { libc::munmap(p, len) };
    s
}

fn write_all(fd: RawFd, mut b: &[u8]) {
    while !b.is_empty() {
        let n = unsafe { libc::write(fd, b.as_ptr().cast(), b.len()) };
        assert!(n > 0, "write to master: {}", std::io::Error::last_os_error());
        b = &b[n as usize..];
    }
}

/// Writes a line to the inherited master and reads the child's answer back through it.
fn talk(master: RawFd, token: &str) {
    write_all(master, format!("{token}\n").as_bytes());
    let want = format!("got:{token}");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = String::new();
    let mut buf = [0u8; 1024];
    while !seen.contains(&want) {
        assert!(Instant::now() < deadline, "no answer to {token} through the master: {seen:?}");
        let mut pfd = libc::pollfd { fd: master, events: libc::POLLIN, revents: 0 };
        if unsafe { libc::poll(&mut pfd, 1, 100) } <= 0 {
            continue;
        }
        let n = unsafe { libc::read(master, buf.as_mut_ptr().cast(), buf.len()) };
        assert!(n > 0, "read from master: {}", std::io::Error::last_os_error());
        seen.push_str(&String::from_utf8_lossy(&buf[..n as usize]));
    }
}

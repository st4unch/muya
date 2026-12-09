//! Harness of the resources-inventory daemon tests that need a real muyad process: its own HOME,
//! PATH and SHELL, so nothing of the host (its tools, its shell start-up files) is ever seen.
#![allow(dead_code)]

use muya_proto::{Control, Decoder, Frame, Role};
use serde_json::Value;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub struct Stack {
    pub dir: PathBuf,
    pub home: PathBuf,
    kids: Vec<Child>,
}

impl Drop for Stack {
    fn drop(&mut self) {
        for k in self.kids.iter_mut().rev() {
            let _ = k.kill();
            let _ = k.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

pub fn script(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // Written beside and renamed in, so a running copy of the old file is never rewritten in place.
    let tmp = path.with_extension("new");
    std::fs::write(&tmp, body).unwrap();
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&tmp, path).unwrap();
}

pub fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

pub fn pids_in(file: &Path) -> Vec<i32> {
    std::fs::read_to_string(file).unwrap_or_default().lines().filter_map(|l| l.trim().parse().ok()).collect()
}

impl Stack {
    /// Folders only; fixtures are written before `launch`.
    pub fn new(tag: &str) -> Stack {
        let dir = PathBuf::from(format!("/tmp/muya-inv-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        Stack { dir, home, kids: vec![] }
    }

    pub fn sock(&self) -> PathBuf {
        self.dir.join("m.sock")
    }

    pub fn state_dir(&self) -> PathBuf {
        self.dir.clone()
    }

    /// Starts ptyd and a muyad with exactly `env` (plus HOME) as its environment.
    pub fn launch(&mut self, env: &[(&str, String)], stderr: Option<std::fs::File>) {
        let ptyd = Command::new(Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ptyd"))
            .env("MUYA_PTYD_EXIT_WITH_PARENT", "1")
            .arg("--socket")
            .arg(self.dir.join("p.sock"))
            .spawn()
            .expect("cargo build --workspace first");
        self.kids.push(ptyd);
        let p = self.dir.join("p.sock");
        wait_for("ptyd", || p.exists());
        let mut c = Command::new(env!("CARGO_BIN_EXE_muyad"));
        c.env_clear().env("HOME", &self.home).env("TMPDIR", std::env::temp_dir());
        for (k, v) in env {
            c.env(k, v);
        }
        c.arg("--socket").arg(self.sock()).arg("--ptyd").arg(&p);
        c.stderr(stderr.map(Stdio::from).unwrap_or_else(Stdio::null));
        self.kids.push(c.spawn().unwrap());
        let m = self.sock();
        wait_for("muyad socket", || m.exists() && UnixStream::connect(&m).is_ok());
    }
}

pub struct App {
    s: UnixStream,
    dec: Decoder,
    next: u64,
    pub events: Vec<(String, Value)>,
}

impl App {
    pub fn connect(sock: &Path) -> App {
        let end = Instant::now() + Duration::from_secs(20);
        let s = loop {
            match UnixStream::connect(sock) {
                Ok(s) => break s,
                Err(e) => {
                    assert!(Instant::now() < end, "{}: {e}", sock.display());
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        };
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let mut a = App { s, dec: Decoder::default(), next: 1, events: vec![] };
        a.send(muya_proto::hello(Role::App, "inv-test"));
        assert!(matches!(a.read_control(), Control::Welcome { .. }));
        a
    }

    fn send(&mut self, c: Control) {
        self.s.write_all(&Frame::Control(c).encode()).unwrap();
    }

    fn read_control(&mut self) -> Control {
        loop {
            while let Some(f) = self.dec.next_frame().unwrap() {
                if let Frame::Control(c) = f {
                    if let Control::Event { name, payload } = c {
                        self.events.push((name, serde_json::from_str(&payload).unwrap_or(Value::Null)));
                        continue;
                    }
                    return c;
                }
            }
            let mut buf = [0u8; 65536];
            let n = self.s.read(&mut buf).unwrap();
            assert!(n > 0, "muyad closed");
            self.dec.push(&buf[..n]);
        }
    }

    pub fn rpc(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let req = self.next;
        self.next += 1;
        self.send(Control::Rpc { req, method: method.into(), params: params.to_string() });
        loop {
            if let Control::RpcReply { req: r, ok, result } = self.read_control() {
                assert_eq!(r, req);
                return if ok { Ok(serde_json::from_str(&result).unwrap()) } else { Err(result) };
            }
        }
    }
}

pub fn json_file(path: &Path, v: Value) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, v.to_string()).unwrap();
}

pub fn empty_tool_candidates() -> (&'static str, String) {
    ("MUYA_TEST_TOOL_CANDIDATES", String::new())
}

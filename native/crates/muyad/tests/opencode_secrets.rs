//! 5.0.18: secret tools from inside a Muya-launched opencode tab. A process that descends from the tab's own
//! process (what opencode's MCP sidecar or `muyactl` is) is tied to that tab by ancestry; a plain shell tab and a
//! process outside any tab are still refused. Real muya-ptyd + muyad + muyactl in a throwaway HOME, TEST values only.
//!
//! The "opencode" is a compiled stand-in named `opencode` (the daemon recognises the TUI by process name) that runs
//! a script as its child. The script calls `muyactl secret exec` exactly as an agent's shell would, so this covers
//! the CLI path of the fix; it does not drive a real model. Needs `cargo build --workspace` (muya-ptyd, muyactl) and `cc`.

use muya_proto::{Control, Decoder, Frame, Role};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

const SECRET: &str = "test-oc-secret-ZZZ999";

struct Env {
    dir: PathBuf,
    home: PathBuf,
    kids: Vec<Child>,
}

impl Drop for Env {
    fn drop(&mut self) {
        for k in self.kids.iter_mut().rev() {
            let _ = k.kill();
            let _ = k.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !ok() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn exe(name: &str) -> PathBuf {
    let p = Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name(name);
    assert!(
        p.exists(),
        "{} is missing: run `cargo build --workspace` first",
        p.display()
    );
    p
}

fn start() -> Env {
    let dir = PathBuf::from(format!("/tmp/muya-ocs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    std::fs::create_dir_all(home.join("bin")).unwrap();
    std::fs::create_dir_all(home.join(".opencode/bin")).unwrap();
    // Stand-ins so nothing reaches the host's own claude / opencode (a real opencode can take 20 s under a fresh HOME).
    for (path, body) in [
        ("bin/claude", "#!/bin/sh\necho '[]'\n"),
        (".opencode/bin/opencode", "#!/bin/sh\necho '[]'\n"),
    ] {
        std::fs::write(home.join(path), body).unwrap();
        std::fs::set_permissions(home.join(path), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // The TUI stand-in: a binary called `opencode`; it draws, then runs $OC_SCRIPT as its child and waits for it.
    let c = dir.join("oc.c");
    std::fs::write(
        &c,
        r#"#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
#include <sys/wait.h>
int main(void) {
    printf("  opencode stand-in\r\n  Build · Stand-in OpenCode\r\n   /work  ctrl+p commands\r\n");
    fflush(stdout);
    pid_t p = fork();
    if (p == 0) { execl("/bin/sh", "sh", "-c", getenv("OC_SCRIPT"), (char *)0); _exit(127); }
    int st; waitpid(p, &st, 0);
    sleep(600);
    return 0;
}
"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("fx")).unwrap();
    let ok = Command::new("cc")
        .arg("-o")
        .arg(dir.join("fx/opencode"))
        .arg(&c)
        .status()
        .expect("cc is needed")
        .success();
    assert!(ok, "compiling the opencode stand-in failed");

    let ptyd = Command::new(exe("muya-ptyd"))
        .env("MUYA_PTYD_EXIT_WITH_PARENT", "1")
        .arg("--socket")
        .arg(dir.join("p.sock"))
        .spawn()
        .unwrap();
    let mut env = Env {
        dir,
        home,
        kids: vec![ptyd],
    };
    let p = env.dir.join("p.sock");
    wait_for("ptyd", || p.exists());
    let muyad = Command::new(env!("CARGO_BIN_EXE_muyad"))
        .env_clear()
        .env("HOME", &env.home)
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", env.home.join("bin").display()),
        )
        .env("SHELL", "/bin/sh")
        .env("MUYA_SSH_BROKER_SOCK", env.dir.join("b.sock"))
        .arg("--socket")
        .arg(env.dir.join("m.sock"))
        .arg("--ptyd")
        .arg(&p)
        .arg("--broker")
        .arg("--state-dir")
        .arg(&env.dir)
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    env.kids.push(muyad);
    let (m, b) = (env.dir.join("m.sock"), env.dir.join("b.sock"));
    wait_for("muyad + broker sockets", || {
        m.exists() && UnixStream::connect(&b).is_ok()
    });
    env
}

struct App {
    s: UnixStream,
    dec: Decoder,
    next: u64,
}

impl App {
    fn connect(sock: &Path) -> Self {
        let s = UnixStream::connect(sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
        let mut a = Self {
            s,
            dec: Decoder::default(),
            next: 1,
        };
        a.send(muya_proto::hello(Role::App, "ocs-test"));
        assert!(matches!(a.read(), Control::Welcome { .. }));
        a
    }
    fn send(&mut self, c: Control) {
        self.s.write_all(&Frame::Control(c).encode()).unwrap();
    }
    fn read(&mut self) -> Control {
        loop {
            while let Some(f) = self.dec.next_frame().unwrap() {
                if let Frame::Control(c) = f {
                    if !matches!(c, Control::Event { .. }) {
                        return c;
                    }
                }
            }
            let mut buf = [0u8; 65536];
            let n = self.s.read(&mut buf).unwrap();
            assert!(n > 0, "muyad closed");
            self.dec.push(&buf[..n]);
        }
    }
    fn rpc(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let req = self.next;
        self.next += 1;
        self.send(Control::Rpc {
            req,
            method: method.into(),
            params: params.to_string(),
        });
        loop {
            if let Control::RpcReply { req: r, ok, result } = self.read() {
                assert_eq!(r, req);
                return if ok {
                    Ok(serde_json::from_str(&result).unwrap())
                } else {
                    Err(result)
                };
            }
        }
    }
    fn spawn(&mut self, argv: Vec<String>, env: Vec<(String, String)>) -> i32 {
        self.send(Control::Spawn {
            argv,
            cwd: "/tmp".into(),
            env,
            cols: 100,
            rows: 30,
            uuid: None,
        });
        loop {
            if let Control::Spawned { pid, .. } = self.read() {
                return pid;
            }
        }
    }
}

fn broker(env: &Env, req: Value) -> Value {
    let mut s = UnixStream::connect(env.dir.join("b.sock")).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    writeln!(s, "{req}").unwrap();
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap_or_else(|_| panic!("not json: {line}"))
}

/// The script an agent's shell would run: ask the broker, through muyactl, to run a program with the secret in its env.
fn script(out: &Path) -> String {
    format!(
        "sleep 2; '{}' secret exec --env TOK=oc_secret -- /bin/sh -c 'echo token=$TOK' >'{}' 2>'{}.err'; echo $? >'{}.rc'; sleep 600",
        exe("muyactl").display(),
        out.display(),
        out.display(),
        out.display()
    )
}

fn read(p: &Path) -> String {
    wait_for(&format!("{}", p.display()), || p.exists());
    std::fs::read_to_string(p).unwrap_or_default()
}

#[test]
fn run_with_secrets_works_from_an_opencode_tab_and_not_from_a_shell_tab() {
    let env = start();
    let mut app = App::connect(&env.dir.join("m.sock"));
    app.rpc("vault.init", json!({"master": "test master pw"}))
        .unwrap();
    app.rpc("vault.add", json!({"label":"oc_secret","description":"","secretKind":"api_key","secret":SECRET,"username":"","group":""})).unwrap();
    let sock = env.dir.join("b.sock").display().to_string();
    let penv = |out: &Path| {
        vec![
            ("MUYA_SSH_BROKER_SOCK".to_string(), sock.clone()),
            ("OC_SCRIPT".to_string(), script(out)),
        ]
    };

    // opencode tab: the stand-in is the tab's own process, the script (muyactl's parent) its child.
    let oc_out = env.dir.join("oc.out");
    let oc_pid = app.spawn(
        vec![env.dir.join("fx/opencode").display().to_string()],
        penv(&oc_out),
    );
    // shell tab: same script, but under a plain shell.
    let sh_out = env.dir.join("sh.out");
    let sh_script = script(&sh_out);
    app.spawn(
        vec!["/bin/sh".into(), "-c".into(), sh_script],
        penv(&sh_out),
    );

    // Allowed: stdout carries the redaction marker, never the value.
    let out = read(&env.dir.join("oc.out.rc"));
    let (stdout, stderr) = (read(&oc_out), read(&env.dir.join("oc.out.err")));
    assert_eq!(
        out.trim(),
        "0",
        "opencode tab refused (pid {oc_pid}): stdout={stdout} stderr={stderr}"
    );
    assert!(
        stdout.contains("token={{muya-secret:oc_secret}}"),
        "expected a redacted token, got: {stdout}"
    );
    assert!(
        !stdout.contains(SECRET) && !stderr.contains(SECRET),
        "the secret value leaked"
    );

    // Refused: the shell tab.
    let rc = read(&env.dir.join("sh.out.rc"));
    let err = read(&env.dir.join("sh.out.err"));
    assert_ne!(rc.trim(), "0", "a plain shell tab must stay refused");
    assert!(
        err.contains("needs a verified Muya session"),
        "shell tab: {err}"
    );

    // Refused: a process outside any tab (this test process talking to the broker directly).
    let r = broker(
        &env,
        json!({"op":"run_with_secrets","cwd":"/tmp","argv":["/bin/echo","hi"],"env":{"TOK":"{{muya-secret:oc_secret}}"}}),
    );
    assert_eq!(r["ok"], false, "{r}");
    assert!(r.to_string().contains("verified Muya session"), "{r}");
    assert!(!r.to_string().contains(SECRET));
}

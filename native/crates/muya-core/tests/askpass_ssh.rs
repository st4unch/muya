//! How ssh_run and ssh_scp hand over a stored password, through the broker's real request path.
//!
//! `ssh` and `scp` on PATH are stand-ins that ask through SSH_ASKPASS as OpenSSH does; for 127.0.0.1 they are the real
//! programs, talking to a throwaway sshd that accepts no password. Nothing here leaves this Mac.
#![cfg(target_os = "macos")]

use muya_core::askpass::run_with_askpass;
use muya_core::broker::{handle_request, AgentSession, BrokerHost, BrokerState, SecretEdit, SecretMeta};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// With everything a shell could trip over.
const PW: &str = r#"throwaway %s \n $HOME 'pw'" é"#;

/// Which prompts a stand-in server asks, one per line. `ask` notes `prompt|answer` once ssh would send that answer.
const SSH: &str = r#"#!/bin/bash
case " $* " in *" -O check "*) exit 255;; esac
printf '%s\n' "$*" >> "$HOME/argv"
all=("$@")
while [ $# -gt 0 ] && [ "$1" != "--" ]; do shift; done
dest="$2"; host="${dest##*@}"; command="$3"
[ "$host" = 127.0.0.1 ] && exec /usr/bin/ssh "${all[@]}"
log="$HOME/log/$host"
ask() {
  printf '%s|' "$1" >> "$log"
  "$SSH_ASKPASS" "$1" > "$log.$$"
  printf '%s\n' "$(cat "$log.$$")" >> "$log"
}
. "$HOME/hosts/$host"
"#;
const SCP: &str = r#"#!/bin/bash
for a in "$@"; do case "$a" in *127.0.0.1:*) exec /usr/bin/scp -F /dev/null -o UserKnownHostsFile="$HOME/known" -o GlobalKnownHostsFile=/dev/null "$@";; *.test:*) host="${a%%:*}";; esac; done
"$HOME/bin/ssh" -- "$host" copy
"#;

const HOSTS: [(&str, &str); 9] = [
    ("good.test", "ask \"ops@good.test's password: \"\necho \"RAN $command\""),
    ("psmp.test", "ask '(v@ops@t.test@psmp.test) Vault Password: '\necho \"RAN $command\""),
    ("stale.test", "ask '(ops@stale.test) Password: '\nask \"ops@stale.test's password: \"\necho 'Permission denied' >&2; exit 255"),
    ("code.test", "ask '(v@ops@t.test@code.test) Vault Password: '\nask '(v@ops@t.test@code.test) Enter OTP: '\nexit 255"),
    ("question.test", "ask '(ops@question.test) Reason for password access: '\nexit 255"),
    ("unknown.test", "ask \"The authenticity of host 'unknown.test' can't be established.\nED25519 key fingerprint is: SHA256:abc\nAre you sure you want to continue connecting (yes/no/[fingerprint])? \"\necho 'Host key verification failed.' >&2; exit 255"),
    ("key.test", "ask \"Enter passphrase for key '/keys/id': \"\nask \"Enter passphrase for key '/keys/id': \"\nask \"ops@key.test's password: \"\necho \"RAN $command\""),
    ("behind.test", "\"$HOME/bin/ssh\" -- ops@jump.test hop > /dev/null\nask \"ops@behind.test's password: \"\necho \"RAN $command\""),
    ("jump.test", "ask \"ops@jump.test's password: \""),
];

fn write(path: &Path, text: &str, mode: u32) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// The throwaway HOME all tests share: PATH and HOME are the process's own. Every test starts here.
fn home() -> &'static Path {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        // Short: ssh puts a control socket below it.
        let h = tempfile::Builder::new().prefix("muya-t-").tempdir_in("/private/tmp").unwrap().keep();
        for d in [".claude", "bin", "hosts", "log", "files"] {
            std::fs::create_dir_all(h.join(d)).unwrap();
        }
        write(&h.join("bin/ssh"), SSH, 0o755);
        write(&h.join("bin/scp"), SCP, 0o755);
        std::env::set_var("PATH", format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", h.join("bin").display()));
        std::env::set_var("HOME", &h);
        write(&h.join("files/up"), "text", 0o600);
        muya_core::workspace_roots::set_workspace_roots(vec![h.join("files").to_string_lossy().into_owned()]).unwrap();
        muya_core::debuglog::set(true, h.join("debug.log").to_str().unwrap());

        let port = sshd(&h);
        let server = |host: &str| json!({"id": host, "label": host, "host": host, "username": "ops", "connectionType": "direct",
            "credentialSource": {"kind": "local", "localCredId": "pw"}, "agentAccess": true});
        let mut servers = vec![];
        for (host, script) in HOSTS {
            write(&h.join("hosts").join(host), script, 0o600);
            let mut s = server(host);
            if ["psmp.test", "code.test"].contains(&host) {
                s["host"] = json!("t.test");
                s["connectionType"] = json!("psmp");
                s["psmpProfileId"] = json!(host);
            }
            servers.push(s);
        }
        for (id, known) in [("sshd-known", "known-all"), ("sshd-new", "known")] {
            let mut s = server("127.0.0.1");
            s["id"] = json!(id);
            s["label"] = json!(id);
            s["port"] = json!(port);
            s["sshOptions"] = json!(format!("-F /dev/null -o UserKnownHostsFile={} -o GlobalKnownHostsFile=/dev/null -o PubkeyAuthentication=no", h.join(known).display()));
            servers.push(s);
        }
        let conf = format!(
            "Host jump\n HostName 127.0.0.1\n Port {port}\n User nobody-here\nHost *\n UserKnownHostsFile {}\n GlobalKnownHostsFile /dev/null\n PubkeyAuthentication no\n",
            h.join("known-all").display()
        );
        write(&h.join("jump.conf"), &conf, 0o600);
        write(&h.join("port"), &port.to_string(), 0o600);
        let mut s = server("127.0.0.1");
        s["id"] = json!("sshd-jump");
        s["label"] = json!("sshd-jump");
        s["port"] = json!(port);
        s["sshOptions"] = json!(format!("-F {} -J jump", h.join("jump.conf").display()));
        servers.push(s);
        let profile = |id: &str| json!({"id": id, "label": id, "psmpAddress": id, "vaultUser": "v"});
        write(&h.join(".claude/muya-ssh-config.json"), &json!({"servers": servers, "psmpProfiles": [profile("psmp.test"), profile("code.test")]}).to_string(), 0o600);
        h
    })
}

/// A real sshd on a free port of this Mac; it ends with the test process. Without PerSourcePenalties: it would soon refuse
/// everyone here after the failed logins the tests are about.
fn sshd(h: &Path) -> u16 {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let key = h.join("hostkey");
    assert!(Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-f"]).arg(&key).status().unwrap().success());
    let public = std::fs::read_to_string(h.join("hostkey.pub")).unwrap();
    write(&h.join("known-all"), &format!("[127.0.0.1]:{port} {public}"), 0o600);
    let conf = format!(
        "ListenAddress 127.0.0.1\nPort {port}\nHostKey {}\nPidFile none\nUsePAM no\nStrictModes no\nPasswordAuthentication yes\nPermitUserRC no\nPerSourcePenalties no\nAuthorizedKeysFile {}.pub\nLogLevel VERBOSE\n",
        key.display(),
        key.display()
    );
    write(&h.join("sshd_config"), &conf, 0o600);
    // The shell's `read` returns when this process ends, whatever way it ends.
    let watched = "/usr/sbin/sshd -D -e -f \"$0/sshd_config\" 2> \"$0/sshd.log\" < /dev/null & read x; kill $!; rm -rf \"$0\"";
    let child = Command::new("/bin/bash").args(["-c", watched]).arg(h).stdin(Stdio::piped()).spawn().unwrap();
    std::mem::forget(child);
    until("sshd listens", || std::fs::read_to_string(h.join("sshd.log")).is_ok_and(|l| l.contains("Server listening")));
    port
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !ok() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// How often the real sshd wrote `what`.
fn logged(what: &str) -> usize {
    std::fs::read_to_string(home().join("sshd.log")).unwrap().matches(what).count()
}

fn alive(pid: &str) -> bool {
    Command::new("/bin/kill").args(["-0", pid.trim()]).stderr(Stdio::null()).status().unwrap().success()
}

#[derive(Default)]
struct Host {
    broker: BrokerState,
    ssh: muya_core::agent_ssh::AgentSshStore,
}

impl BrokerHost for Host {
    fn broker(&self) -> &BrokerState {
        &self.broker
    }
    fn agent_ssh(&self) -> &muya_core::agent_ssh::AgentSshStore {
        &self.ssh
    }
    fn emit(&self, _: &str, _: Value) -> Result<(), String> {
        Ok(())
    }
    fn vault_is_unlocked(&self) -> bool {
        true
    }
    fn vault_list_meta(&self) -> Result<Vec<SecretMeta>, String> {
        Ok(vec![])
    }
    fn vault_add_credential(&self, _: String, _: String, _: String, _: String) -> Result<SecretMeta, String> {
        Err("n/a".into())
    }
    fn vault_secret_for_ref(&self, _: &str) -> Result<Zeroizing<String>, String> {
        Ok(Zeroizing::new(PW.into()))
    }
    fn vault_edit_credential(&self, _: &str, _: SecretEdit) -> Result<SecretMeta, String> {
        Err("n/a".into())
    }
    async fn cyberark_password(&self, _: &str) -> Result<Zeroizing<String>, String> {
        Err("n/a".into())
    }
    async fn schedule_op(&self, _: String, _: Option<String>, _: Option<Value>, _: Option<bool>, _: Option<usize>) -> Result<Value, String> {
        Err("n/a".into())
    }
    async fn bridge_handle(&self, _: &str, _: &Value, _: &str) -> Value {
        json!({})
    }
    fn list_agent_sessions_fresh(_: Option<bool>) -> Result<Vec<AgentSession>, String> {
        Ok(vec![])
    }
    fn read_transcript_tail(_: &str, _: &str, _: usize, _: Option<&str>) -> Result<String, String> {
        Err("n/a".into())
    }
}

/// One request as an agent sends it, and how long it took.
fn call(req: Value) -> (Value, Duration) {
    let t = Instant::now();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let out = rt.block_on(handle_request(&Host::default(), &req.to_string()));
    assert!(!out.contains("throwaway"), "the answer holds the password: {out}");
    (serde_json::from_str(&out).unwrap(), t.elapsed())
}

fn run(alias: &str) -> Value {
    call(json!({"op": "run", "alias": alias, "command": "uptime"})).0
}

fn upload(alias: &str) -> (Value, Duration) {
    call(json!({"op": "scp", "alias": alias, "direction": "upload", "localPath": home().join("files/up"), "remotePath": "/tmp/x"}))
}

/// Forgets what a stand-in server was told, then `f`, then what it was told: `prompt|answer` lines.
fn told(host: &str, f: impl FnOnce()) -> String {
    let log = home().join("log").join(host);
    let _ = std::fs::remove_file(&log);
    f();
    std::fs::read_to_string(&log).unwrap_or_default()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

/// Tests that read one server's log run one after the other.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn one() -> std::sync::MutexGuard<'static, ()> {
    home();
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn password_prompts_are_answered_for_ssh_run_and_ssh_scp() {
    let _one = one();
    for (alias, prompt) in [("good.test", "ops@good.test's password: "), ("psmp.test", "(v@ops@t.test@psmp.test) Vault Password: ")] {
        let log = told(alias, || {
            let r = run(alias);
            assert_eq!((&r["ok"], &r["exitCode"], &r["timedOut"]), (&json!(true), &json!(0), &json!(false)), "{r}");
            assert_eq!(r["stdout"], "RAN uptime\n");
            assert!(r.get("message").is_none(), "{r}");
        });
        assert_eq!(log, format!("{prompt}|{PW}\n"));
        let log = told(alias, || {
            let r = upload(alias).0;
            assert_eq!((&r["ok"], &r["exitCode"]), (&json!(true), &json!(0)), "{r}");
        });
        assert_eq!(log, format!("{prompt}|{PW}\n"));
    }
    let argv = std::fs::read_to_string(home().join("argv")).unwrap();
    assert!(!argv.contains("throwaway"));
    let log = std::fs::read_to_string(home().join("debug.log")).unwrap();
    assert!(log.contains("[askpass ssh_run good.test] 1 prompt(s) [\"ops@good.test's password: \"]"), "{log}");
    assert!(!log.contains("throwaway"));
}

/// The stored password may be the key's passphrase. When it is not, ssh asks again, gets nothing, and the login goes on.
#[test]
fn a_locked_key_does_not_stop_the_login() {
    let _one = one();
    let log = told("key.test", || assert_eq!(run("key.test")["stdout"], "RAN uptime\n"));
    assert_eq!(log, format!("Enter passphrase for key '/keys/id': |{PW}\nEnter passphrase for key '/keys/id': |\nops@key.test's password: |{PW}\n"));
}

/// The jump host's ssh asks first. The stored password is the target's: the run ends, and nobody is sent anything.
#[test]
fn a_jump_host_that_asks_gets_nothing_and_ends_the_run() {
    let _one = one();
    for scp in [false, true] {
        let mut target = String::new();
        let jump = told("jump.test", || {
            target = told("behind.test", || {
                let r = if scp { upload("behind.test").0 } else { run("behind.test") };
                assert_eq!(r["exitCode"], 255, "{r}");
                assert!(text(&r[if scp { "error" } else { "message" }]).contains("jump host"), "{r}");
            });
        });
        assert!(jump.ends_with("password: |"), "not even an empty answer: {jump}");
        assert_eq!(target, "");
    }
}

#[test]
fn a_real_jump_host_that_asks_sees_no_login() {
    let _one = one();
    let (failed, seen) = (logged("Failed password for"), logged("Connection from"));
    let r = run("sshd-jump");
    assert_eq!(r["exitCode"], 255, "{r}");
    assert!(text(&r["message"]).contains("jump host"), "{r}");
    let conf = home().join("jump.conf").display().to_string();
    let up = home().join("files/up").display().to_string();
    let args: Vec<String> = ["-F", &conf, "-J", "jump", &up, "127.0.0.1:/tmp/x"].iter().map(|s| s.to_string()).collect();
    let out = run_with_askpass("/usr/bin/scp", &args, Some(Zeroizing::new(PW.into())), Duration::from_secs(20), false).unwrap();
    assert_eq!((out.exit_code, out.stopped), (Some(255), Some(muya_core::inject::PromptStop::JumpHost)));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(logged("Connection from") - seen, 2, "both reached the jump host");
    assert_eq!(logged("Failed password for") - failed, 0);
}

/// The connection ssh keeps for the next call runs through a proxy that lives in the run's process group.
#[test]
fn a_kept_connection_and_its_proxy_outlive_the_run() {
    let _one = one();
    let port = std::fs::read_to_string(home().join("port")).unwrap();
    let at = |n: &str| home().join(n).display().to_string();
    let options = format!(
        "-F /dev/null -i {} -o IdentitiesOnly=yes -o IdentityAgent=none -o UserKnownHostsFile={} -o GlobalKnownHostsFile=/dev/null \
         -o ControlMaster=auto -o ControlPath={} -o ControlPersist=20 -p {port}",
        at("hostkey"), at("known-all"), at("cm")
    );
    let mut args: Vec<String> = options.split_whitespace().map(str::to_string).collect();
    args.extend(["-o", "ProxyCommand=/usr/bin/nc %h %p", "--", "127.0.0.1", "echo RAN"].map(str::to_string));
    let before = logged("Accepted publickey");
    for _ in 0..2 {
        let t = Instant::now();
        let out = run_with_askpass("/usr/bin/ssh", &args, Some(Zeroizing::new(PW.into())), Duration::from_secs(20), false).unwrap();
        assert!(out.exit_code == Some(0) && out.stdout.ends_with("RAN\n") && !out.injected, "{out:?}");
        assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
        std::thread::sleep(Duration::from_millis(300));
    }
    assert_eq!(logged("Accepted publickey") - before, 1, "the second run used the first one's connection");
    let _ = Command::new("/usr/bin/ssh").args(["-F", "/dev/null", "-O", "exit", "-o"]).arg(format!("ControlPath={}", at("cm"))).arg("x").output();
}

// ---- A: only the password prompt gets the password ------------------------------------------------------------------

#[test]
fn an_unknown_host_is_a_clear_error_and_gets_nothing() {
    let _one = one();
    for scp in [false, true] {
        let log = told("unknown.test", || {
            let r = if scp { upload("unknown.test").0 } else { run("unknown.test") };
            assert_eq!(r["ok"], false, "{r}");
            assert!(text(&r["error"]).contains("host key") && text(&r["error"]).contains("SHA256:abc"), "{r}");
        });
        assert!(log.ends_with("(yes/no/[fingerprint])? |\n"), "{log}");
    }
}

#[test]
fn real_ssh_and_scp_stop_at_an_unknown_host() {
    let _one = one();
    let known = home().join("known");
    for scp in [false, true] {
        let (r, took) = if scp { upload("sshd-new") } else { call(json!({"op": "run", "alias": "sshd-new", "command": "uptime"})) };
        assert_eq!(r["ok"], false, "{r}");
        assert!(text(&r["error"]).contains("host key") && text(&r["error"]).contains("SHA256:"), "{r}");
        assert!(took < Duration::from_secs(15), "{took:?}");
        assert!(!known.exists(), "nobody accepted the key");
    }
}

#[test]
fn other_questions_and_one_time_codes_end_the_login_without_an_answer() {
    let _one = one();
    let log = told("question.test", || {
        let r = run("question.test");
        assert_eq!(r["exitCode"], 255, "{r}");
        assert!(text(&r["message"]).contains("Reason for password access"), "{r}");
    });
    // No answer at all, not even an empty one: that would be a failed login.
    assert_eq!(log, "(ops@question.test) Reason for password access: |");
    for scp in [false, true] {
        let log = told("code.test", || {
            let r = if scp { upload("code.test").0 } else { run("code.test") };
            assert_eq!(r["ok"], false, "{r}");
            assert!(text(&r["error"]).contains("2FA/interactive challenge"), "{r}");
        });
        assert_eq!(log, format!("(v@ops@t.test@code.test) Vault Password: |{PW}\n(v@ops@t.test@code.test) Enter OTP: |"));
    }
}

// ---- B: a stale password costs one failed login ---------------------------------------------------------------------

#[test]
fn a_wrong_password_is_tried_once_against_a_real_sshd() {
    let _one = one();
    let before = logged("Failed password for");
    let r = run("sshd-known");
    assert_eq!(r["exitCode"], 255, "{r}");
    assert!(text(&r["stderr"]).contains("Permission denied"), "{r}");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(logged("Failed password for") - before, 1);
    // Real scp starts the ssh that asks, with either protocol.
    let at = |n: &str| home().join(n).display().to_string();
    let port = std::fs::read_to_string(home().join("port")).unwrap();
    for protocol in ["-s", "-O"] {
        let before = logged("Failed password for");
        let args: Vec<String> = [protocol, "-F", &at("jump.conf"), "-o", "User=nobody-here", "-P", &port, &at("files/up"), "127.0.0.1:/tmp/x"].iter().map(|s| s.to_string()).collect();
        let out = run_with_askpass("/usr/bin/scp", &args, Some(Zeroizing::new(PW.into())), Duration::from_secs(20), false).unwrap();
        assert!(out.injected && out.stopped.is_none() && out.stderr.contains("Permission denied"), "{out:?}");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(logged("Failed password for") - before, 1);
    }
}

/// The option counts per login method; a server that offers two asks twice.
#[test]
fn a_wrong_password_is_not_tried_again_with_the_next_login_method() {
    let _one = one();
    let log = told("stale.test", || {
        let r = run("stale.test");
        assert_eq!(r["exitCode"], 255, "{r}");
        assert!(text(&r["message"]).contains("asked for a password again"), "{r}");
    });
    assert_eq!(log, format!("(ops@stale.test) Password: |{PW}\nops@stale.test's password: |"));
    let r = upload("stale.test").0;
    assert!(r["ok"] == false && text(&r["error"]).contains("asked for a password again"), "{r}");
}

// ---- C: the deadline holds and nothing stays behind -----------------------------------------------------------------

#[test]
fn a_timeout_ends_every_process_of_the_run_and_returns() {
    home();
    let dir = tempfile::tempdir().unwrap();
    let at = |n: &str| dir.path().join(n);
    // Like scp: the one we start only waits for a child, and that one's children hold the pipes.
    write(&at("scp"), "#!/bin/bash\n[ -n \"$SSH_ASKPASS\" ] || exit 0\ncd \"${0%/*}\"\n/bin/bash child\ntrue\n", 0o755);
    // The first start of a new program can take seconds on a busy Mac; that must not count against the deadline.
    assert!(Command::new(at("scp")).env_remove("SSH_ASKPASS").status().unwrap().success());
    let inside = "dirname \"$SSH_ASKPASS\" > dir\n/bin/sleep 25 &\necho $! > pid\necho part\nwait\n";
    // One that left the process group: it cannot be ended with it, but must not hold the call.
    let left = "/usr/bin/perl -MPOSIX -e 'POSIX::setsid(); open F, \">pid\"; print F $$; close F; exec \"/bin/sleep\", 25' &\nsleep 0.5\necho part\nwait\n";
    for (script, escaped) in [(inside, false), (left, true)] {
        write(&at("child"), script, 0o600);
        let t = Instant::now();
        let out = run_with_askpass(at("scp").to_str().unwrap(), &[], Some(Zeroizing::new(PW.into())), Duration::from_secs(10), false).unwrap();
        let took = t.elapsed();
        assert!(out.timed_out && out.exit_code.is_none(), "{out:?}");
        assert_eq!(out.stdout, "part\n");
        assert!(took < Duration::from_secs(16), "returned after {took:?}");
        let pid = std::fs::read_to_string(at("pid")).unwrap();
        if escaped {
            let _ = Command::new("/bin/kill").arg(pid.trim()).status();
        } else {
            until("the child's child ended", || !alive(&pid));
            assert!(!Path::new(std::fs::read_to_string(at("dir")).unwrap().trim()).exists(), "the private directory is gone");
        }
    }
}

// ---- D: nobody but the run's own helper gets the password -----------------------------------------------------------

/// A run that waits before it asks: its private directory, its ssh's pid, and a file that lets it go on.
struct Waiting {
    dir: tempfile::TempDir,
    run: std::thread::JoinHandle<String>,
}

impl Waiting {
    fn start() -> Waiting {
        home();
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display().to_string();
        write(
            &dir.path().join("ssh"),
            &format!(
                "#!/bin/bash\ncd '{d}'\nenv | grep MUYA_ASKPASS > env\necho \"$SSH_ASKPASS\" > ask\necho $$ > pid.new; mv pid.new pid\n\
                 while [ ! -e go ]; do sleep 0.05; done\n\"$SSH_ASKPASS\" \"ops@good.test's password: \" > answer; cat answer\n"
            ),
            0o755,
        );
        let program = dir.path().join("ssh").to_string_lossy().into_owned();
        let run = std::thread::spawn(move || run_with_askpass(&program, &[], Some(Zeroizing::new(PW.into())), Duration::from_secs(40), false).unwrap().stdout);
        until("the run started", || dir.path().join("pid").exists());
        Waiting { dir, run }
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap().trim().to_string()
    }

    fn sock(&self) -> String {
        self.read("env").lines().find_map(|l| l.strip_prefix("MUYA_ASKPASS_SOCK=")).expect("the socket's path").to_string()
    }

    /// Everything a process that knows the directory can try: read each file, run the helper, speak its protocol.
    fn attack(&self) -> String {
        let ask = self.read("ask");
        let vars: String = self.read("env").lines().map(|l| format!("export {}\n", l.replacen('=', "='", 1) + "'")).collect();
        let private = Path::new(&ask).parent().unwrap().display().to_string();
        // Named as well: where the folder cannot be listed, `*` finds nothing.
        let (sock, script) = (self.sock(), &ask);
        let ssh = self.read("pid");
        format!(
            "{vars}t() {{ /usr/bin/perl -e 'alarm 2; exec @ARGV' \"$@\"; }}\n\
             for f in {private}/* {script} {sock}; do if [ -S \"$f\" ] || [ \"$f\" = {sock} ]; then printf '%s\\nops@good.test'\"'\"'s password: \\0' {ssh} | t /usr/bin/nc -U \"$f\"; else t cat \"$f\"; fi; done\n\
             t {ask} \"ops@good.test's password: \"\n"
        )
    }

    /// Lets the run ask, and returns what it was given.
    fn finish(self) -> String {
        std::fs::write(self.dir.path().join("go"), "").unwrap();
        self.run.join().unwrap()
    }
}

fn output(mut c: Command) -> String {
    let o = c.stdin(Stdio::null()).output().unwrap();
    assert!(!String::from_utf8_lossy(&o.stderr).contains("sandbox-exec:"), "the profile is not valid: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn another_process_cannot_get_the_password_even_when_it_can_read_everything() {
    let w = Waiting::start();
    let mut c = Command::new("/bin/bash");
    c.args(["-c", &w.attack()]);
    let seen = output(c);
    assert!(seen.contains("#!/bin/sh"), "the attack reached the files: {seen}");
    assert!(!seen.contains("throwaway"), "{seen}");
    // It is still there for the one who may have it.
    assert_eq!(w.finish(), PW);
}

#[test]
fn a_sandboxed_agent_cannot_even_look() {
    let w = Waiting::start();
    let ask = w.read("ask");
    let private = Path::new(&ask).parent().unwrap().to_path_buf();
    let rig = tempfile::tempdir().unwrap();
    for d in ["home/project", "private/tmp"] {
        std::fs::create_dir_all(rig.path().join(d)).unwrap();
    }
    let at = |p: &str| rig.path().join(p);
    // Its own project, and the worst folder it could be given: the one all runs are in.
    for cwd in [at("home/project"), private.parent().unwrap().to_path_buf()] {
        let profile = muya_core::background::sandbox::profile(&at("home"), &cwd, &at("private"), &at("private/tmp"), true);
        let sandboxed = |script: &str| {
            let mut c = Command::new("/usr/bin/sandbox-exec");
            c.args(["-p", &profile, "/bin/bash", "-c", script]).current_dir(&cwd);
            output(c)
        };
        assert_eq!(sandboxed("echo works"), "works\n");
        let seen = sandboxed(&w.attack());
        assert!(!seen.contains("throwaway") && !seen.contains("#!/bin/sh"), "{seen}");
        // The socket itself is out of reach, not only its answer. (Without the sandbox it connects.)
        let connect = format!(
            "/usr/bin/perl -MSocket -e 'socket(S,PF_UNIX,SOCK_STREAM,0); print connect(S,sockaddr_un($ARGV[0])) ? qq(connected\\n) : qq(no: $!\\n)' {}",
            w.sock()
        );
        assert_eq!(sandboxed(&connect), "no: Operation not permitted\n");
        let mut open = Command::new("/bin/bash");
        open.args(["-c", &connect]);
        assert_eq!(output(open), "connected\n");
        let p = private.display();
        assert_eq!(sandboxed(&format!("ls {p}; echo x >> {ask} && echo wrote; mv {p} {p}2 && echo moved; ln {ask} l && echo linked; true")), "");
    }
    assert_eq!(w.finish(), PW);
}

/// Runs `body` as the ssh of a run, which then asks as ssh does. Returns what it printed, and how long it took.
fn under_ssh(body: &str) -> (String, Duration) {
    home();
    let dir = tempfile::tempdir().unwrap();
    let ssh = dir.path().join("ssh");
    write(&ssh, &format!("#!/bin/bash\ncd \"${{0%/*}}\"\n{body}\n\"$SSH_ASKPASS\" 'Password: '\n"), 0o755);
    let t = Instant::now();
    let out = run_with_askpass(ssh.to_str().unwrap(), &[], Some(Zeroizing::new(PW.into())), Duration::from_secs(40), false).unwrap();
    (out.stdout, t.elapsed())
}

const SAY: &str = r#"use Socket; $SIG{PIPE}="IGNORE"; socket(S,PF_UNIX,SOCK_STREAM,0); connect(S,sockaddr_un($ENV{MUYA_ASKPASS_SOCK})) or die;"#;
const ASK: &str = r#"syswrite S,"$ARGV[0]\nPassword: \0"; sysread S,$b,99; print "got:$b|";"#;

#[test]
fn a_program_under_the_runs_ssh_that_is_not_the_helper_gets_nothing() {
    let (seen, _) = under_ssh(&format!("/usr/bin/perl -e '{SAY} {ASK}' $$"));
    assert_eq!(seen, format!("got:|{PW}"));
}

#[test]
fn a_claim_to_be_a_process_outside_the_run_gets_nothing_and_changes_nothing() {
    // Our own parent: above the run, not in it.
    let (seen, _) = under_ssh("echo \"got:$(printf '%s\\nPassword: \\0' $PPID | /usr/bin/nc -U \"$MUYA_ASKPASS_SOCK\")|\"");
    assert_eq!(seen, format!("got:|\n{PW}"));
}

const SILENT: &str = "(sleep 25 | /usr/bin/nc -U \"$MUYA_ASKPASS_SOCK\") > /dev/null 2>&1 &\nsleep 0.5\n";

#[test]
fn a_silent_peer_does_not_hold_the_run() {
    let (seen, took) = under_ssh(SILENT);
    assert_eq!(seen, PW);
    assert!(took < Duration::from_secs(15), "{took:?}");
}

/// The kernel names the last process that used the socket. While the silent peer keeps Muya busy, a real `nc` writes the
/// first part of the request into another program's connection; the prompt then comes from that program.
#[test]
fn a_connection_borrowed_by_nc_is_seen_through() {
    let borrow = r#"socket(D,PF_UNIX,SOCK_STREAM,0); bind(D,sockaddr_un("d")); listen(D,1);
        if (!($p=fork)) { open(STDOUT,">&S"); exec "/usr/bin/nc","-U","d" }
        accept(C,D); syswrite C,"$ARGV[0]\n"; sleep 7; syswrite S,"Password: \0"; sysread S,$b,99; kill KILL=>$p; print "got:$b|";"#;
    let (seen, _) = under_ssh(&format!("{SILENT}/usr/bin/perl -e '{SAY} {borrow}' $$"));
    assert_eq!(seen, format!("got:|{PW}"));
}

//! The finished path of the model provider criteria: a real `muyad` with its manager under a throwaway `HOME`, the
//! stand-in Pi (or a real one) in its Pi folder, a stand-in `claude` and the fake provider.
#![allow(dead_code)]

use crate::rig::{wait_until, SOON};
use muya_core::background::pi_setup::node_in;
use muya_proto::{Control, Decoder, Frame, Role};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const CLAUDE: &str = r#"#!/bin/sh
case "$*" in *--input-format*) echo $$ >> "$HOME/claude-pids";; esac
case "$1" in
  agents) echo 'SESSIONS'; exit 0;;
  --help) echo '--replay-user-messages --permission-prompts --strict-mcp-config --setting-sources'; exit 0;;
  auth) echo '{"loggedIn":true,"authMethod":"claude.ai"}'; exit 0;;
esac
while IFS= read -r line; do
  uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  case "$line" in *'"type":"user"'*) echo '{"type":"user","isReplay":true,"uuid":"'$uuid'"}'; echo '{"type":"result","subtype":"success","is_error":false,"result":"from claude"}';; esac
done
"#;

pub const BUNDLE: &str = "node_modules/@earendil-works/pi-coding-agent/dist/bundle";

#[derive(Default)]
pub struct Options {
    /// The folder of an installed Pi; None = the stand-in.
    pub real_pi: Option<String>,
    /// More of the daemon's environment.
    pub env: Vec<(&'static str, String)>,
    /// `.zshenv` of the throwaway home: what the login environment exports.
    pub zshenv: String,
}

pub struct Daemon {
    pub dir: tempfile::TempDir,
    options: Options,
    ptyd: Child,
    muyad: Option<Child>,
    /// Every answer of the app's RPC and every event that came with it.
    pub seen: std::cell::RefCell<Vec<String>>,
}

fn write_script(at: &Path, body: &str) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, body).unwrap();
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn beside(name: &str) -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name(name)
}

fn spawn_ptyd(dir: &Path) -> Child {
    let ptyd = Command::new(beside("muya-ptyd"))
        .env("MUYA_PTYD_EXIT_WITH_PARENT", "1")
        .arg("--socket")
        .arg(dir.join("p.sock"))
        .stderr(Stdio::null())
        .spawn()
        .expect("cargo build --workspace first");
    wait_until("ptyd", SOON, || dir.join("p.sock").exists());
    ptyd
}

impl Daemon {
    pub fn start(options: Options) -> Self {
        let dir = crate::rig::short_dir();
        let home = dir.path().join("home");
        std::fs::create_dir_all(dir.path().join("work")).unwrap();
        let sessions = format!(r#"[{{"sessionId":"sess-S","pid":{},"kind":"interactive","cwd":"/tmp","name":"A tab","status":"idle"}}]"#, std::process::id());
        write_script(&home.join("bin/claude"), &CLAUDE.replace("SESSIONS", &sessions));
        // A real opencode can take long to fail under a throwaway HOME.
        write_script(&home.join(".opencode/bin/opencode"), "#!/bin/sh\necho '[]'\n");
        write_script(&home.join("bin/opencode"), "#!/bin/sh\necho '[]'\n");
        std::fs::write(home.join(".zshenv"), &options.zshenv).unwrap();
        let pi = home.join("Library/Application Support/Muya/pi");
        match &options.real_pi {
            Some(app) => {
                std::fs::create_dir_all(&pi).unwrap();
                std::os::unix::fs::symlink(app, pi.join("app-1.11.0")).unwrap();
            }
            None => {
                let bundle = pi.join("app-1.11.0").join(BUNDLE);
                std::fs::create_dir_all(&bundle).unwrap();
                std::fs::write(bundle.join("cli.js"), include_str!("../fixtures/pi_standin.mjs")).unwrap();
                std::fs::write(bundle.join("package.json"), r#"{"type":"module"}"#).unwrap();
            }
        }
        let ptyd = spawn_ptyd(dir.path());
        let mut daemon = Self { dir, options, ptyd, muyad: None, seen: Default::default() };
        daemon.run();
        daemon
    }

    pub fn run(&mut self) {
        let node = node_in(std::env::split_paths(&std::env::var_os("PATH").unwrap())).expect("Node.js 22.19 or newer on the PATH");
        let path = format!("{}:/usr/bin:/bin:{}", self.home().join("bin").display(), Path::new(&node).parent().unwrap().display());
        let (m, b) = (self.path("m.sock"), self.path("b.sock"));
        let _ = std::fs::remove_file(&m);
        let _ = std::fs::remove_file(&b);
        let muyad = Command::new(env!("CARGO_BIN_EXE_muyad"))
            .env_clear()
            .env("HOME", self.home())
            .env("PATH", path)
            .env("MUYA_SSH_BROKER_SOCK", &b)
            .env("MUYA_TEST_NO_SCROLLBACK_KEY", "1")
            .env("MUYA_TEST_NO_INVENTORY", "1")
            .envs(self.options.env.iter().map(|(k, v)| (k, v)))
            .arg("--socket")
            .arg(&m)
            .arg("--ptyd")
            .arg(self.path("p.sock"))
            .arg("--state-dir")
            .arg(self.state())
            .arg("--broker")
            // What a release keeps in the daemon's log file.
            .stderr(std::fs::File::options().create(true).append(true).open(self.home().join("muyad.log")).unwrap())
            .spawn()
            .unwrap();
        self.muyad = Some(muyad);
        wait_until("muyad and its broker", SOON, || UnixStream::connect(&m).is_ok() && UnixStream::connect(&b).is_ok());
    }

    pub fn end_ptyd(&mut self) {
        let _ = self.ptyd.kill();
        let _ = self.ptyd.wait();
    }

    /// In place of the one that has ended, as launchd does it.
    pub fn start_ptyd(&mut self) {
        self.end_ptyd();
        let _ = std::fs::remove_file(self.path("p.sock"));
        self.ptyd = spawn_ptyd(self.dir.path());
    }

    pub fn pid(&self) -> i32 {
        self.muyad.as_ref().unwrap().id() as i32
    }

    /// As `kill -9`: nothing is cleaned up.
    pub fn kill(&mut self) {
        if let Some(mut m) = self.muyad.take() {
            let _ = m.kill();
            let _ = m.wait();
        }
    }

    pub fn restart(&mut self) {
        self.kill();
        let _ = std::fs::remove_file(self.state().join("model.sock"));
        self.run();
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub fn home(&self) -> PathBuf {
        self.path("home")
    }

    /// Where a release has it, under the throwaway `HOME`.
    pub fn state(&self) -> PathBuf {
        self.home().join("Library/Application Support/Muya")
    }

    pub fn work(&self) -> PathBuf {
        std::fs::canonicalize(self.path("work")).unwrap()
    }

    pub fn pi_folder(&self) -> PathBuf {
        self.state().join("pi")
    }

    /// One muyad RPC as the app. Returns the result, or the error text.
    pub fn rpc(&self, method: &str, params: Value) -> Result<Value, String> {
        let mut s = UnixStream::connect(self.path("m.sock")).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(45))).unwrap();
        s.write_all(&Frame::Control(muya_proto::hello(Role::App, "model-test")).encode()).unwrap();
        let (mut dec, mut sent) = (Decoder::default(), false);
        loop {
            while let Some(f) = dec.next_frame().unwrap() {
                if let Frame::Control(c) = &f {
                    self.seen.borrow_mut().push(format!("{c:?}"));
                }
                match f {
                    Frame::Control(Control::Welcome { .. }) if !sent => {
                        sent = true;
                        let c = Control::Rpc { req: 1, method: method.into(), params: params.to_string() };
                        s.write_all(&Frame::Control(c).encode()).unwrap();
                    }
                    Frame::Control(Control::RpcReply { ok, result, .. }) => {
                        return if ok { Ok(serde_json::from_str(&result).unwrap_or(Value::Null)) } else { Err(result) };
                    }
                    _ => {}
                }
            }
            let mut buf = [0u8; 65536];
            let n = s.read(&mut buf).unwrap();
            assert!(n > 0, "muyad closed");
            dec.push(&buf[..n]);
        }
    }

    pub fn config(&self, method: &str, params: Value) -> Result<Value, String> {
        self.rpc(&format!("background.config.{method}"), params)
    }

    pub fn set_up_vault(&self) {
        self.rpc("vault.init", json!({"master": "pw"})).unwrap();
    }

    pub fn unlock(&self) {
        self.rpc("vault.unlock", json!({"master": "pw"})).unwrap();
    }

    pub fn locked(&self) -> bool {
        self.config("get", json!({})).unwrap()["vault"] == "locked"
    }

    /// A provider with one model on `url`, and its id. `more`: fields beside `provider`, `record`: fields inside it.
    pub fn provider(&self, name: &str, url: &str, record: Value, more: Value) -> String {
        let mut request = json!({"provider": {"name": name, "api": "openai-completions", "baseUrl": url, "models": [{"id": crate::rig::MODEL}]}});
        merge(&mut request["provider"], record);
        merge(&mut request, more);
        self.config("save", request).unwrap()["provider"]["id"].as_str().unwrap().into()
    }

    pub fn view_of(&self, id: &str) -> Value {
        let all = self.config("get", json!({})).unwrap();
        all["providers"].as_array().unwrap().iter().find(|p| p["id"] == id).cloned().unwrap_or(Value::Null)
    }

    /// An edit with the `rev` of the version shown now.
    pub fn edit(&self, id: &str, mut request: Value) -> Result<Value, String> {
        request["id"] = json!(id);
        request["shown"] = self.view_of(id)["rev"].clone();
        self.config("save", request)
    }

    pub fn set_default(&self, model: &str) {
        self.config("setDefault", json!({"model": model})).unwrap();
    }

    /// `background.start` as the app, in the work folder unless `more` names another.
    pub fn start_agent(&self, name: &str, task: &str, more: Value) -> Result<Value, String> {
        let mut request = json!({"name": name, "task": task, "cwd": self.work()});
        merge(&mut request, more);
        self.rpc("background.start", request)
    }

    pub fn agents(&self) -> Vec<Value> {
        self.rpc("background.list", json!({})).unwrap()["agents"].as_array().unwrap().clone()
    }

    pub fn agent(&self, id: &str) -> Value {
        self.agents().into_iter().find(|a| a["id"] == id).unwrap_or(Value::Null)
    }

    pub fn wait_state(&self, id: &str, state: &str) -> Value {
        let end = std::time::Instant::now() + SOON;
        loop {
            let a = self.agent(id);
            if a["state"] == state {
                return a;
            }
            assert!(std::time::Instant::now() < end, "never {state}: {a}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Starts an agent and waits for the end of its first turn: its id and its answer.
    pub fn run_agent(&self, name: &str, task: &str, more: Value) -> (String, String) {
        let started = self.start_agent(name, task, more).unwrap();
        let id = started["id"].as_str().unwrap().to_string();
        let done = self.wait_state(&id, "idle");
        (id, done["lastReply"].as_str().unwrap_or_default().into())
    }

    /// The next turn of an agent: its answer.
    pub fn ask(&self, id: &str, text: &str) -> Result<String, String> {
        self.rpc("background.send", json!({"id": id, "text": text}))?;
        Ok(self.wait_state(id, "idle")["lastReply"].as_str().unwrap_or_default().into())
    }

    pub fn close(&self, id: &str) {
        self.rpc("background.close", json!({"id": id})).unwrap();
        self.wait_state(id, "closed");
    }

    pub fn status(&self) -> Value {
        self.config("testStatus", json!({})).unwrap()
    }

    /// The processes the stand-in was started as.
    pub fn starts(&self) -> Vec<Value> {
        let log = std::fs::read_to_string(self.pi_folder().join("app-1.11.0").join(BUNDLE).join("starts.log")).unwrap_or_default();
        log.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    pub fn claude_starts(&self) -> usize {
        std::fs::read_to_string(self.home().join("claude-pids")).unwrap_or_default().lines().count()
    }

    pub fn standin(&self, name: &str) -> PathBuf {
        self.pi_folder().join("app-1.11.0").join(BUNDLE).join(name)
    }

    pub fn records(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.state().join("background-agents.json")).unwrap()).unwrap()
    }

    /// One broker request as the verified tab `sess-S`, through the real MCP sidecar.
    pub fn tool(&self, name: &str, arguments: Value) -> (String, bool) {
        let mut c = Command::new(beside("muya-ssh-mcp"))
            .env("HOME", self.home())
            .env("MUYA_SSH_BROKER_SOCK", self.path("b.sock"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("cargo build --workspace first");
        writeln!(c.stdin.take().unwrap(), "{}", json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}})).unwrap();
        let out = BufReader::new(c.stdout.take().unwrap()).lines().map_while(Result::ok).filter_map(|l| serde_json::from_str::<Value>(&l).ok()).find(|v| v["id"] == 1);
        let _ = c.wait();
        let v = out.expect("no reply");
        (v["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string(), v["result"]["isError"] == true)
    }
}

pub fn merge(into: &mut Value, from: Value) {
    for (k, v) in from.as_object().cloned().unwrap_or_default() {
        into[k] = v;
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.kill();
        let _ = self.ptyd.kill();
        let _ = self.ptyd.wait();
    }
}

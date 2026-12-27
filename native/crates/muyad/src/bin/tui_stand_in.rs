//! Stands in for `claude`, `codex` and `opencode` in the tests of docs/prd-background-agent-notify.md (AC-13): a copy named like one of
//! them draws that program's recorded screens in a real terminal, has a working input box, and calls Muya's tools through the real sidecar.
//! `$HOME/stand-in/$STAND_IN.log` says what reached it; one JSON object per line in `….cmd` tells it what to do.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Me {
    program: String,
    log: PathBuf,
    text: String,
    /// A whole screen of a file that is shown instead of the box. It takes keys as one key press each.
    shows: Option<String>,
    busy: Option<Instant>,
    /// So many Enters are not taken.
    deaf: u64,
    note: String,
    /// Comes up on top a moment after the next paste.
    ambush: Option<String>,
    soon: Option<Instant>,
    /// Begins to work for so long with the next paste, as if a prompt that was queued had its turn.
    works: Option<u64>,
    /// What Claude's Ctrl+S put aside. It comes back with the next Enter, or with Ctrl+S in an empty box.
    aside: Option<String>,
    /// Ctrl+S does nothing, as in a Claude where that key was given away.
    keeps: bool,
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/screens/{name}.vt"))).unwrap_or_default().replace('\n', "")
}

fn say(log: &Path, v: Value) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
        let _ = f.write_all(format!("{v}\n").as_bytes());
    }
}

impl Me {
    fn draw(&self) {
        let mut o = String::from("\x1b[?25h\x1b[0m\x1b[2J");
        if let Some(s) = &self.shows {
            o += &fixture(s);
        } else {
            let busy = self.busy.is_some();
            // opencode's box ends with its lower edge.
            let wide = if self.program == "opencode" { 76 } else { 94 };
            let mut rows: Vec<String> = self.text.chars().collect::<Vec<_>>().chunks(wide).map(|c| c.iter().collect()).collect();
            let n = rows.len().max(1);
            let end = rows.last().map_or(0, |r| r.chars().count());
            let at = |y: usize, s: &str| format!("\x1b[{y};1H\x1b[0m\x1b[2K{s}\x1b[0m");
            match self.program.as_str() {
                "claude" => {
                    o += &fixture("claude/empty");
                    let line = format!("\x1b[38;2;136;136;136m{}", "─".repeat(100));
                    rows.resize(n, String::new());
                    rows[n - 1] += "\x1b[7m \x1b[0m";
                    o += &at(27 - n, &format!("{:>98}", if self.aside.is_some() { "◐ medium · /effort · draft stashed" } else { "◐ medium · /effort" }));
                    o += &at(28 - n, &line);
                    for (i, r) in rows.iter().enumerate() {
                        o += &at(29 - n + i, &format!("{}{r}", if i == 0 { "❯ " } else { "  " }));
                    }
                    o += &at(29, &line);
                    o += &at(30, if busy { "  ⏸ manual mode on · esc to interrupt" } else { "  ⏸ manual mode on · ? for shortcuts" });
                    o += "\x1b[?25l";
                }
                "codex" => {
                    o += &fixture("codex/empty-placeholder");
                    if busy {
                        o += &at(12, "• Working (0s • esc to interrupt)");
                    }
                    for (i, r) in rows.iter().enumerate() {
                        o += &at(13 + i, &format!("{}{r}", if i == 0 { "\x1b[1m›\x1b[0m " } else { "  " }));
                    }
                    o += &at(13 + n, "");
                    o += &at(14 + n, "  stub-model default · /tmp/w");
                    o += &format!("\x1b[{};{}H", 12 + n, 3 + end);
                }
                _ => {
                    o += &fixture("opencode/rebuilt-empty");
                    rows.resize(n, String::new());
                    for (i, r) in rows.iter().enumerate() {
                        o += &at(10 + i, &format!("  ┃  {r}"));
                    }
                    o += &(at(10 + n, "  ┃") + &at(11 + n, "  ┃  Reviewer · Big Pickle OpenCode") + &at(12 + n, &format!("  ╹{}", "▀".repeat(80))));
                    o += &at(13 + n, if busy { "   ⬝⬝⬝■■■■■  esc interrupt        tab agents  ctrl+p commands" } else { "   /tmp/w                    8.2K (4%)  ctrl+p commands" });
                    o += &format!("\x1b[{};{}H", 9 + n, 6 + end);
                }
            }
        }
        // Something that moves and means nothing.
        o += &format!("\x1b7\x1b[1;60H\x1b[0m{}\x1b8", self.note);
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(o.as_bytes());
        let _ = out.flush();
    }

    fn enter(&mut self) {
        if self.deaf > 0 {
            self.deaf -= 1;
            return say(&self.log, json!({"enter": "ignored"}));
        }
        let text = std::mem::take(&mut self.text);
        say(&self.log, json!({"submit": text, "busy": self.busy.is_some()}));
        self.text = self.aside.take().unwrap_or_default();
        self.busy = Some(Instant::now() + Duration::from_millis(300));
    }

    fn paste(&mut self, s: &str) {
        self.soon = self.ambush.is_some().then(|| Instant::now() + Duration::from_millis(100));
        if let Some(ms) = self.works.take() {
            self.busy = Some(Instant::now() + Duration::from_millis(ms));
        }
        // What the code of opencode 2.4.6 does with a long paste.
        if self.program == "opencode" && s.chars().count() > 150 { self.text += "[Pasted ~1 lines]" } else { self.text += s }
    }

    /// Returns what is left: an escape sequence whose end has not come yet.
    fn keys(&mut self, mut s: String) -> String {
        if self.shows.is_some() {
            say(&self.log, json!({"keys": s}));
            return String::new();
        }
        while let Some(c) = s.chars().next() {
            if let Some(rest) = s.strip_prefix("\x1b[200~") {
                let Some(end) = rest.find("\x1b[201~") else { return s };
                let part = rest[..end].to_string();
                self.paste(&part);
                s = rest[end + 6..].to_string();
                continue;
            }
            match c {
                '\r' => self.enter(),
                '\x7f' => {
                    self.text.pop();
                }
                '\x03' => self.text.clear(),
                '\x13' if self.program == "claude" => {
                    say(&self.log, json!({"ctrl-s": self.text}));
                    if self.keeps {
                    } else if self.text.is_empty() {
                        self.text = self.aside.take().unwrap_or_default();
                    } else {
                        self.aside = Some(std::mem::take(&mut self.text));
                    }
                }
                '\x1b' => return String::new(),
                // Codex and Claude take a suggestion or complete a name with it.
                '\t' => self.text += "tabbed",
                c if !c.is_control() => self.text.push(c),
                _ => {}
            }
            s = s[c.len_utf8()..].to_string();
        }
        s
    }
}

type Pipe = Arc<Mutex<Option<(Child, BufReader<std::process::ChildStdout>)>>>;

/// Through the sidecar, which stays open as that of a real client does.
fn call(pipe: &Pipe, home: &Path, log: PathBuf, what: Value) {
    let (pipe, bin) = (pipe.clone(), home.join("bin/muya-ssh-mcp"));
    std::thread::spawn(move || {
        let mut p = pipe.lock().unwrap();
        let fresh = p.is_none();
        let (child, out) = p.get_or_insert_with(|| {
            let mut c = Command::new(bin).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
            let o = BufReader::new(c.stdout.take().unwrap());
            (c, o)
        });
        let mut ask = |v: Value| {
            writeln!(child.stdin.as_mut().unwrap(), "{v}").unwrap();
            loop {
                let mut l = String::new();
                if out.read_line(&mut l).unwrap_or(0) == 0 {
                    return Value::Null;
                }
                let r: Value = serde_json::from_str(&l).unwrap_or_default();
                if r["id"] == v["id"] {
                    return r;
                }
            }
        };
        if fresh {
            ask(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "stand-in", "version": "1"}}}));
        }
        let r = ask(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": what}));
        say(&log, json!({"answer": r["result"]}));
    });
}

static ENDS: AtomicBool = AtomicBool::new(false);

extern "C" fn slow_end(_: i32) {
    ENDS.store(true, SeqCst);
}

fn leave(pipe: &Pipe, listed: &Path) {
    print!("\x1b[?2004l\x1b[?25h\x1b[0m\x1b[2J\x1b[H");
    let _ = std::io::stdout().flush();
    if let Some((mut c, _)) = pipe.lock().unwrap().take() {
        let _ = c.kill();
    }
    let _ = std::fs::remove_file(listed);
    // A shell without a line editor would keep the raw mode.
    let _ = Command::new("/bin/stty").arg("sane").status();
}

fn main() {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let dir = home.join("stand-in");
    let args: Vec<String> = std::env::args().collect();
    let program = Path::new(&args[0]).file_name().unwrap().to_string_lossy().into_owned();
    let tab = std::env::var("STAND_IN");
    if args.get(1).is_some_and(|a| a == "--version") {
        return println!("999.0.2 (Claude Code)");
    }
    if tab.is_err() {
        // As a program that is asked something, or as a background agent.
        say(&dir.join("starts.log"), json!([program, args.get(1)]));
        if program == "claude" && args.get(1).is_some_and(|a| a == "agents") {
            let all: Vec<Value> = std::fs::read_dir(&dir).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "claude")).filter_map(|e| serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok()).collect();
            return println!("{}", json!(all));
        }
        if program == "claude" {
            use std::os::unix::process::CommandExt;
            panic!("{}", Command::new(home.join("bin/worker")).args(&args[1..]).exec());
        }
        return println!("[]");
    }
    let name = tab.unwrap();
    let mut me = Me { program, log: dir.join(format!("{name}.log")), text: String::new(), shows: std::env::var("STAND_IN_SHOWS").ok(), busy: None, deaf: 0, note: String::new(), ambush: None, soon: None, works: None, aside: None, keeps: false };
    let (cmd, listed) = (dir.join(format!("{name}.cmd")), dir.join(format!("{name}.claude")));
    // What Claude 2.1.358 keeps about itself. An older one does not, and finds the file of a dead process that had its pid.
    let own = home.join(format!(".claude/sessions/{}.json", std::process::id()));
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let old = std::env::var("STAND_IN_OLD").is_ok();
    let list = |id: &str| {
        let (id_there, at) = if old { ("ses_dead", since - 3_600_000) } else { (id, since) };
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(&own, json!({"pid": std::process::id(), "sessionId": id_there, "startedAt": at}).to_string()).unwrap();
        std::fs::write(&listed, json!({"sessionId": id, "pid": std::process::id(), "kind": "interactive", "cwd": "/tmp", "name": name, "status": "idle"}).to_string()).unwrap()
    };
    if me.program == "claude" {
        list(&args.iter().position(|a| a == "--resume").map_or_else(|| format!("sess-{}", std::process::id()), |i| args[i + 1].clone()));
    }
    // One that takes a while to end, for the test of a session refresh. Only a flag: the box is shown until then.
    if std::env::var("STAND_IN_SLOW_END").is_ok() {
        unsafe { libc::signal(libc::SIGTERM, slow_end as *const () as usize) };
    }
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        libc::tcgetattr(0, &mut t);
        libc::cfmakeraw(&mut t);
        libc::tcsetattr(0, libc::TCSANOW, &t);
    }
    print!("\x1b[?2004h");
    me.draw();
    say(&me.log, json!({"started": std::process::id()}));
    let pipe = Pipe::default();
    let mut left = String::new();
    let mut ends: Option<Instant> = None;
    loop {
        if ENDS.load(SeqCst) && ends.is_none() {
            say(&me.log, json!({"asked": "to end"}));
            ends = Some(Instant::now() + Duration::from_secs(4));
        }
        if ends.is_some_and(|e| Instant::now() > e) {
            leave(&pipe, &listed);
            return;
        }
        let mut p = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
        let some = unsafe { libc::poll(&mut p, 1, 15) } > 0;
        let mut changed = some;
        if some {
            let mut b = [0u8; 4096];
            let n = std::io::stdin().read(&mut b).unwrap_or(0);
            if n == 0 {
                break;
            }
            left = me.keys(left + &String::from_utf8_lossy(&b[..n]));
        }
        if me.busy.is_some_and(|b| Instant::now() > b) {
            me.busy = None;
            changed = true;
        }
        if me.soon.is_some_and(|b| Instant::now() > b) {
            me.soon = None;
            me.shows = me.ambush.take();
            changed = true;
        }
        let taken = cmd.with_extension("taken");
        if std::fs::rename(&cmd, &taken).is_ok() {
            changed = true;
            for v in std::fs::read_to_string(&taken).unwrap().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
                if let Some(s) = v.get("show") {
                    me.shows = s.as_str().map(str::to_string);
                }
                if let Some(ms) = v["busy"].as_u64() {
                    me.busy = Some(Instant::now() + Duration::from_millis(ms));
                }
                if let Some(s) = v["ambush"].as_str() {
                    me.ambush = Some(s.into());
                }
                me.works = v["works"].as_u64().or(me.works);
                me.keeps = v["keeps"].as_bool().unwrap_or(me.keeps);
                me.deaf = v["deaf"].as_u64().unwrap_or(me.deaf);
                if let Some(s) = v["session"].as_str() {
                    list(s);
                }
                if v["nofile"] == true {
                    let _ = std::fs::remove_file(&own);
                }
                if let Some(on) = v["mouse"].as_bool() {
                    print!("\x1b[?1000{0}\x1b[?1006{0}", if on { 'h' } else { 'l' });
                }
                if let Some(on) = v["pastes"].as_bool() {
                    print!("\x1b[?2004{}", if on { 'h' } else { 'l' });
                }
                if v["call"].is_object() {
                    call(&pipe, &home, me.log.clone(), v["call"].clone());
                }
                if let Some(c) = v["run"].as_str() {
                    let _ = Command::new("/bin/sh").args(["-c", c]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
                }
                if v["exit"] == true {
                    leave(&pipe, &listed);
                    return;
                }
                for i in 0..v["moves"].as_u64().unwrap_or(0) {
                    me.note = format!("{i}");
                    me.draw();
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
        if changed {
            me.draw();
        }
    }
}

//! Tells the agent CLIs on this Mac where Muya's tools are. Without the entry in its own configuration a Claude, Codex or
//! opencode knows nothing of Muya: no tools, no background agents, no crews.
//!
//! Each CLI gets the entry once. What the user does with it afterwards stays: an entry that is there is never changed, and one
//! that was removed is not put back (`agent-tools.json` in Muya's folder remembers who had it). A CLI that is installed later
//! gets its entry before a tab with it opens, or at the next round.
//!
//! Claude and Codex write their own files (`mcp add`), so their locks and formats stay theirs.

use crate::inventory::tools::{run_command, Outcome, Resolver, ResolverConfig, RunEnd};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const ENTRY: &str = "muya-mcp";
const ADD_TIMEOUT: Duration = Duration::from_secs(10);
/// Between two rounds for the CLIs that were not there, and after a failure before a tab waits for the same thing again.
const ROUND: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Client {
    Claude,
    Codex,
    Opencode,
}

pub const CLIENTS: [Client; 3] = [Client::Claude, Client::Codex, Client::Opencode];

impl Client {
    pub fn name(self) -> &'static str {
        match self {
            Client::Claude => "claude",
            Client::Codex => "codex",
            Client::Opencode => "opencode",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Done {
    Added,
    /// The entry was there already.
    Present,
    /// The user took the entry out; Muya does not put it back.
    Removed,
    NotInstalled,
}

pub struct Setup {
    home: PathBuf,
    state: PathBuf,
    helper: PathBuf,
    resolver: Resolver,
    tried: Mutex<BTreeMap<Client, (bool, Instant)>>,
}

impl Setup {
    pub fn new(home: &Path, state: &Path, helper: &Path, cfg: ResolverConfig) -> Setup {
        Setup { home: home.into(), state: state.into(), helper: helper.into(), resolver: Resolver::new(cfg), tried: Mutex::default() }
    }

    fn known(&self) -> Result<BTreeMap<String, bool>, String> {
        match std::fs::read(&self.state) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", self.state.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(format!("{}: {e}", self.state.display())),
        }
    }

    fn remember(&self, c: Client) -> Result<(), String> {
        let mut known = self.known()?;
        if known.insert(c.name().into(), true) == Some(true) {
            return Ok(());
        }
        if let Some(dir) = self.state.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        crate::credstore::atomic_write(&self.state, &serde_json::to_vec(&known).map_err(|e| e.to_string())?)
    }

    /// Does the CLI's own configuration name Muya's helper, under any name? Err = the file cannot be read, so nothing is written.
    fn present(&self, c: Client) -> Result<bool, String> {
        let read = |p: PathBuf| match std::fs::read_to_string(&p) {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", p.display())),
        };
        let json = |s: String| serde_json::from_str::<Value>(&s).map_err(|e| format!("the {} configuration is not valid JSON: {e}", c.name()));
        match c {
            Client::Claude => Ok(read(self.home.join(".claude.json"))?.map(json).transpose()?.is_some_and(|v| named(&v["mcpServers"]))),
            Client::Codex => {
                let Some(s) = read(self.home.join(".codex/config.toml"))? else { return Ok(false) };
                let doc: Value = toml_edit::de::from_str(&s).map_err(|e| format!("the codex configuration is not valid TOML: {e}"))?;
                Ok(named(&doc["mcp_servers"]))
            }
            Client::Opencode => {
                let dir = self.home.join(".config/opencode");
                // The variant with comments is only searched: opencode reads both files.
                if read(dir.join("opencode.jsonc"))?.is_some_and(|s| s.contains(ENTRY) || s.contains(crate::app_location::MCP_BIN_NAME)) {
                    return Ok(true);
                }
                Ok(read(dir.join("opencode.json"))?.map(json).transpose()?.is_some_and(|v| named(crate::fs::opencode_servers(&v))))
            }
        }
    }

    fn add(&self, c: Client, bin: &Path) -> Result<(), String> {
        let helper = self.helper.to_string_lossy();
        let args: Vec<&str> = match c {
            Client::Claude => vec!["mcp", "add", "--scope", "user", ENTRY, "--", &helper],
            Client::Codex => vec!["mcp", "add", ENTRY, "--", &helper],
            Client::Opencode => {
                let file = self.home.join(".config/opencode/opencode.json");
                return crate::fs::install_opencode_mcp_at(&file, ENTRY.into(), helper.into_owned(), vec![]);
            }
        };
        let mut cmd = Command::new(bin);
        // In the home folder no project's settings apply. The CLI may be a script that needs the program beside it.
        cmd.args(args).current_dir(&self.home).env("HOME", &self.home);
        if let Some(dir) = bin.parent() {
            let path = std::env::var_os("PATH").unwrap_or_default();
            if let Ok(path) = std::env::join_paths(std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&path))) {
                cmd.env("PATH", path);
            }
        }
        match run_command(cmd, Instant::now() + ADD_TIMEOUT, 4096, false).end {
            RunEnd::Exited(Some(0)) => Ok(()),
            RunEnd::Exited(code) => Err(format!("`{} mcp add` ended with {code:?}", c.name())),
            RunEnd::TimedOut => Err(format!("`{} mcp add` took too long", c.name())),
            RunEnd::SpawnFailed => Err(format!("`{}` could not be started", c.name())),
        }
    }

    pub fn ensure(&self, c: Client) -> Result<Done, String> {
        if self.present(c)? {
            self.remember(c)?;
            return Ok(Done::Present);
        }
        if self.known()?.contains_key(c.name()) {
            return Ok(Done::Removed);
        }
        self.resolver.refresh();
        let Outcome::Found(bin) = self.resolver.resolve(c.name()).outcome else { return Ok(Done::NotInstalled) };
        self.add(c, &bin)?;
        if !self.present(c)? {
            return Err(format!("{} accepted the entry, but its configuration does not have it", c.name()));
        }
        self.remember(c)?;
        Ok(Done::Added)
    }

    /// [`Setup::ensure`] at most once while it works, and not again within [`ROUND`] after a failure or a missing CLI unless
    /// `now` says the CLI is about to run. One at a time, so tabs that open together wait for the same entry.
    fn settle(&self, c: Client, now: bool) {
        let mut tried = self.tried.lock().unwrap_or_else(|e| e.into_inner());
        if tried.get(&c).is_some_and(|(settled, at)| *settled || (!now && at.elapsed() < ROUND)) {
            return;
        }
        let r = self.ensure(c);
        match &r {
            Ok(Done::Added) => eprintln!("muyad: told {} where Muya's tools are", c.name()),
            Err(e) => eprintln!("muyad: {} does not know Muya's tools: {e}", c.name()),
            _ => {}
        }
        let settled = !matches!(r, Ok(Done::NotInstalled)) && r.is_ok();
        // After a failure a tab must not wait again and again.
        tried.insert(c, (settled || (now && r.is_err()), Instant::now()));
    }

    fn all_settled(&self) -> bool {
        let tried = self.tried.lock().unwrap_or_else(|e| e.into_inner());
        CLIENTS.iter().all(|c| tried.get(c).is_some_and(|t| t.0))
    }
}

fn named(servers: &Value) -> bool {
    let ours = |v: &Value| {
        let program = v["command"].as_str().or_else(|| v["command"][0].as_str());
        program.and_then(|p| Path::new(p).file_name()).is_some_and(|f| f == crate::app_location::MCP_BIN_NAME)
    };
    servers.as_object().is_some_and(|m| m.iter().any(|(k, v)| k == ENTRY || ours(v)))
}

/// The CLIs a tab's command line starts.
fn clients_in(argv: &[String]) -> Vec<Client> {
    let words: Vec<&str> = argv.iter().flat_map(|a| a.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))).collect();
    CLIENTS.into_iter().filter(|c| words.contains(&c.name())).collect()
}

static SETUP: OnceLock<Setup> = OnceLock::new();

/// Begins the rounds in the background. Only for the installed app: a development build must not write itself into the user's CLIs.
pub fn start(exe: &Path, helper: &Path) {
    if crate::app_location::bundle_root_from_exe(&exe.to_string_lossy()).is_none() || !helper.is_file() {
        return;
    }
    // The helper beside a translocated app is gone when the app quits.
    if crate::app_location::path_is_translocated(&helper.to_string_lossy()) {
        return;
    }
    let (Some(home), Some(data)) = (std::env::var_os("HOME").map(PathBuf::from), dirs_next::data_dir()) else { return };
    let state = data.join("com.staunch.muya/agent-tools.json");
    if SETUP.set(Setup::new(&home, &state, helper, ResolverConfig::from_env(&home))).is_err() {
        return;
    }
    std::thread::spawn(|| {
        let Some(s) = SETUP.get() else { return };
        loop {
            CLIENTS.into_iter().for_each(|c| s.settle(c, false));
            if s.all_settled() {
                return;
            }
            std::thread::sleep(ROUND);
        }
    });
}

/// Before a tab starts one of the CLIs: a CLI reads its tool list only when it starts.
pub fn before_tab(argv: &[String]) {
    clients_in(argv).into_iter().for_each(|c| before_start(c, true));
}

/// [`before_tab`] for a tab that opens as a plain shell and gets the CLI typed into it: the app asks where the CLI is first.
/// `installed` is that answer.
pub fn before_start(c: Client, installed: bool) {
    if let (true, Some(s)) = (installed, SETUP.get()) {
        s.settle(c, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A home with stand-ins for the CLIs that do what `mcp add` does to the files.
    fn world(tools: &[&str]) -> (tempfile::TempDir, Setup) {
        let t = tempfile::tempdir().unwrap();
        let (home, bin) = (t.path().join("home"), t.path().join("bin"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        tools.iter().for_each(|n| install(t.path(), n));
        // A busy machine must not turn into "not installed" here.
        let cfg = ResolverConfig { budget: Duration::from_secs(60), step_cut: Duration::from_secs(30), ..ResolverConfig::with_defaults(home.clone(), vec![bin], None, vec![]) };
        let s = Setup::new(&home, &t.path().join("data/agent-tools.json"), Path::new("/opt/x/muya-ssh-mcp"), cfg);
        (t, s)
    }

    fn install(root: &Path, name: &str) {
        let body = match name {
            "claude" => r#"[ "$1" = --version ] && { echo "2.1.0 (Claude Code)"; exit 0; }
[ "$*" = "mcp add --scope user muya-mcp -- /opt/x/muya-ssh-mcp" ] || exit 9
echo add >> "$HOME/calls"; echo '{"mcpServers":{"muya-mcp":{"command":"/opt/x/muya-ssh-mcp"}}}' > "$HOME/.claude.json""#,
            "codex" => r#"[ "$1" = --version ] && { echo "codex-cli 0.180.0"; exit 0; }
[ "$*" = "mcp add muya-mcp -- /opt/x/muya-ssh-mcp" ] || exit 9
mkdir -p "$HOME/.codex"; printf '[mcp_servers.muya-mcp]\ncommand = "/opt/x/muya-ssh-mcp"\n' >> "$HOME/.codex/config.toml""#,
            _ => "echo 1.0.0",
        };
        let p = root.join("bin").join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_new_mac_gets_the_entry_in_every_cli_once() {
        let (t, s) = world(&["claude", "codex", "opencode"]);
        for c in CLIENTS {
            assert_eq!(s.ensure(c), Ok(Done::Added), "{c:?}");
            assert_eq!(s.ensure(c), Ok(Done::Present), "{c:?}");
        }
        let v: Value = serde_json::from_slice(&std::fs::read(t.path().join("home/.config/opencode/opencode.json")).unwrap()).unwrap();
        assert_eq!(v["mcp"]["muya-mcp"]["command"][0], "/opt/x/muya-ssh-mcp");
    }

    #[test]
    fn an_entry_the_user_removed_stays_away() {
        let (t, s) = world(&["claude", "codex", "opencode"]);
        for (c, file) in CLIENTS.into_iter().zip([".claude.json", ".codex/config.toml", ".config/opencode/opencode.json"]) {
            s.ensure(c).unwrap();
            std::fs::remove_file(t.path().join("home").join(file)).unwrap();
            assert_eq!(s.ensure(c), Ok(Done::Removed), "{c:?}");
            assert!(!t.path().join("home").join(file).exists(), "{c:?}");
        }
    }

    #[test]
    fn the_newer_opencode_layout_is_read_and_kept() {
        let (t, s) = world(&["opencode"]);
        let f = t.path().join("home/.config/opencode/opencode.json");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, r#"{"mcp":{"servers":{"mine":{"type":"local","command":["/bin/cat"]}}}}"#).unwrap();
        assert_eq!(s.ensure(Client::Opencode), Ok(Done::Added));
        assert_eq!(s.ensure(Client::Opencode), Ok(Done::Present));
        let v: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
        assert_eq!(v["mcp"]["servers"].as_object().unwrap().len(), 2);
    }

    #[test]
    fn an_entry_that_is_there_is_left_as_it_is_and_its_removal_counts() {
        let (t, s) = world(&["claude", "codex", "opencode"]);
        let home = t.path().join("home");
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::create_dir_all(home.join(".config/opencode")).unwrap();
        let files = [
            (".claude.json", r#"{"mcpServers":{"mine":{"command":"/elsewhere/muya-ssh-mcp"}},"projects":{}}"#),
            (".codex/config.toml", "# mine\n[mcp_servers.\"muya-mcp\"]\ncommand = \"other\"\n"),
            (".config/opencode/opencode.jsonc", "{ // mine\n \"mcp\": { \"muya-mcp\": { \"enabled\": false } } }"),
        ];
        for (c, (f, text)) in CLIENTS.into_iter().zip(files) {
            std::fs::write(home.join(f), text).unwrap();
            assert_eq!(s.ensure(c), Ok(Done::Present), "{c:?}");
            assert_eq!(std::fs::read_to_string(home.join(f)).unwrap(), text);
            std::fs::remove_file(home.join(f)).unwrap();
            assert_eq!(s.ensure(c), Ok(Done::Removed), "{c:?}");
        }
    }

    #[test]
    fn a_configuration_that_cannot_be_read_is_not_touched() {
        let (t, s) = world(&["claude", "codex", "opencode"]);
        let home = t.path().join("home");
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::create_dir_all(home.join(".config/opencode")).unwrap();
        for (c, f) in CLIENTS.into_iter().zip([".claude.json", ".codex/config.toml", ".config/opencode/opencode.json"]) {
            std::fs::write(home.join(f), "{ broken = ").unwrap();
            assert!(s.ensure(c).is_err(), "{c:?}");
            assert_eq!(std::fs::read_to_string(home.join(f)).unwrap(), "{ broken = ");
        }
    }

    #[test]
    fn a_cli_that_is_installed_later_gets_the_entry_before_its_first_tab() {
        let (t, s) = world(&[]);
        CLIENTS.into_iter().for_each(|c| s.settle(c, false));
        assert!(!s.all_settled() && !t.path().join("home/.claude.json").exists());
        install(t.path(), "claude");
        s.settle(Client::Claude, true);
        assert!(s.present(Client::Claude).unwrap());
        s.settle(Client::Claude, true);
        assert_eq!(std::fs::read_to_string(t.path().join("home/calls")).unwrap(), "add\n");
    }

    #[test]
    fn a_failed_add_is_not_remembered_and_delays_one_tab_only() {
        let (t, s) = world(&["claude"]);
        std::fs::write(t.path().join("bin/claude"), "#!/bin/sh\n[ \"$1\" = --version ] && { echo 2.1.0; exit 0; }\necho x >> \"$HOME/calls\"; exit 1\n").unwrap();
        s.settle(Client::Claude, true);
        s.settle(Client::Claude, true);
        assert_eq!(std::fs::read_to_string(t.path().join("home/calls")).unwrap(), "x\n");
        assert!(s.known().unwrap().is_empty(), "the next start of Muya tries again");
    }

    #[test]
    fn the_command_line_of_a_tab_names_its_cli() {
        let of = |s: &str| clients_in(&["/bin/zsh".into(), "-lic".into(), s.into()]);
        assert_eq!(of("exec claude --permission-mode auto"), [Client::Claude]);
        assert_eq!(of("'/Users/x/.local/bin/codex' --no-daemon"), [Client::Codex]);
        assert_eq!(of("cd ~/claude-control-plane; ls"), []);
    }
}

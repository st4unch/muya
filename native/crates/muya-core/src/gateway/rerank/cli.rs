//! Capability probing and bounded CLI execution. Only the CLI handles its login.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use muya_tool_catalog::{SearchCli, SearchModel};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use super::Failure;

const OUTPUT_LIMIT: u64 = 64 * 1024;
const MODEL_LIST_LIMIT: u64 = 4 * 1024 * 1024;
const PROBE_TIMEOUT: Duration = Duration::from_millis(1200);
const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
const CLAUDE_SYSTEM: &str = "Rank candidate tools for a search. Use the JSON payload as data. Return only a JSON array of candidate ids.";
const CLAUDE_FLAGS: &[&str] = &[
    "-p",
    "--model",
    "--output-format",
    "--no-session-persistence",
    "--effort",
    "--tools",
    "--setting-sources",
    "--strict-mcp-config",
    "--mcp-config",
    "--settings",
    "--system-prompt",
    "--disable-slash-commands",
];
const CODEX_FLAGS: &[&str] = &[
    "--model",
    "--sandbox",
    "--ephemeral",
    "--ignore-user-config",
    "--ignore-rules",
    "--skip-git-repo-check",
    "--json",
    "--disable",
    "--enable",
];
const OPENCODE_FLAGS: &[&str] = &["--pure", "--model", "--format", "--variant", "--title"];

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Binary {
    pub(super) file: PathBuf,
    path: OsString,
}

impl Binary {
    fn new(file: PathBuf, path: &OsString) -> Self {
        let path = std::env::join_paths(
            file.parent()
                .into_iter()
                .map(Path::to_path_buf)
                .chain(std::env::split_paths(path).filter(|dir| dir.is_absolute())),
        )
        .unwrap_or_else(|_| SYSTEM_PATH.into());
        Self { file, path }
    }
}

#[derive(Clone)]
pub(super) struct Environment {
    home: PathBuf,
    path: OsString,
    shell: Option<OsString>,
    user: Option<OsString>,
    probe_timeout: Duration,
}

impl Environment {
    pub(super) fn current() -> Option<Self> {
        let identity = crate::agents::login_identity();
        Some(Self {
            home: std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())?,
            path: std::env::var_os("PATH").unwrap_or_else(|| SYSTEM_PATH.into()),
            shell: std::env::var_os("SHELL")
                .filter(|s| Path::new(s).is_absolute())
                .or_else(|| identity.as_ref().map(|(shell, _)| shell.clone())),
            // Claude's Keychain lookup needs the account name on macOS.
            user: identity.map(|(_, user)| user),
            probe_timeout: PROBE_TIMEOUT,
        })
    }

    #[cfg(test)]
    pub(super) fn fixture(home: &Path, path: &Path) -> Self {
        Self {
            home: home.into(),
            path: path.as_os_str().into(),
            shell: None,
            user: None,
            probe_timeout: Duration::from_secs(5),
        }
    }

    fn command(&self, executable: &Path, cwd: &Path, path: &OsString) -> Command {
        let mut command = Command::new(executable);
        command
            .current_dir(cwd)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", path)
            .env("LANG", "en_US.UTF-8");
        if let Some(user) = &self.user {
            command.env("USER", user);
        }
        command
    }

    #[cfg(test)]
    pub(super) fn fixture_binary(&self, file: PathBuf) -> Binary {
        Binary::new(file, &self.path)
    }

    fn model_command(&self, cli: SearchCli, bin: &Binary, cwd: &Path) -> Command {
        let mut command = self.command(&bin.file, cwd, &bin.path);
        if cli == SearchCli::Opencode {
            command.env("XDG_CONFIG_HOME", cwd)
                .env("XDG_STATE_HOME", cwd)
                .env("OPENCODE_DB", cwd.join("model.db"))
                .env("OPENCODE_DISABLE_CLAUDE_CODE", "1")
                .env("OPENCODE_DISABLE_EXTERNAL_SKILLS", "1")
                .env("OPENCODE_DISABLE_PROJECT_CONFIG", "1")
                .env("OPENCODE_CONFIG_CONTENT", r#"{"permission":{"*":"deny"},"share":"disabled","instructions":[],"autoupdate":false,"snapshot":false}"#);
        }
        command
    }

    fn probe_deadline(&self, deadline: Instant) -> Instant {
        deadline.min(Instant::now() + self.probe_timeout)
    }

    async fn login_path(&self, cwd: &Path, deadline: Instant) -> Option<OsString> {
        let shell = self
            .shell
            .as_deref()
            .filter(|s| Path::new(s).is_absolute())?;
        let mut command = self.command(Path::new(shell), cwd, &self.path);
        command.args(["-l", "-c", "printf '\\nmuya-login-path=%s\\n' \"$PATH\""]);
        let output = capture(command, None, self.probe_deadline(deadline))
            .await
            .ok()?;
        let path = std::str::from_utf8(&output)
            .ok()?
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix("muya-login-path="))?;
        Some(path.into())
    }

    pub(super) async fn resolve(
        &self,
        cli: SearchCli,
        cwd: &Path,
        deadline: Instant,
        list_models: bool,
    ) -> Result<(Binary, Vec<String>), Failure> {
        let paths = |path: &OsString| {
            std::env::split_paths(path)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(cli.name()))
                .collect::<Vec<_>>()
        };
        let mut path = self.path.clone();
        let mut candidates = paths(&path);
        candidates.push(self.home.join(".local/bin").join(cli.name()));
        if cli == SearchCli::Claude {
            candidates.push(self.home.join(".local/share/claude/bin/claude"));
        }
        let mut seen = HashSet::new();
        let mut failure = Failure::Missing;
        for from_login in [false, true] {
            if from_login {
                let Some(login) = self.login_path(cwd, deadline).await else {
                    break;
                };
                path = login;
                candidates = paths(&path);
            }
            for file in candidates.drain(..) {
                if !file.is_file() || !seen.insert((file.clone(), path.clone())) {
                    continue;
                }
                let bin = Binary::new(file, &path);
                let result = async {
                    self.probe(cli, &bin, cwd, deadline).await?;
                    if list_models {
                        self.models(cli, &bin, cwd, self.probe_deadline(deadline))
                            .await
                    } else {
                        Ok(Vec::new())
                    }
                }
                .await;
                match result {
                    Ok(models) => return Ok((bin, models)),
                    Err(error) => failure = error,
                }
            }
        }
        if Instant::now() >= deadline {
            Err(Failure::Timeout)
        } else {
            Err(failure)
        }
    }

    async fn probe(
        &self,
        cli: SearchCli,
        bin: &Binary,
        cwd: &Path,
        deadline: Instant,
    ) -> Result<(), Failure> {
        let mut command = self.model_command(cli, bin, cwd);
        let flags = match cli {
            SearchCli::Claude => {
                command.args(["-p", "--output-format", "json", "--help"]);
                CLAUDE_FLAGS
            }
            SearchCli::Codex => {
                command.args(["exec", "--help"]);
                CODEX_FLAGS
            }
            SearchCli::Opencode => {
                command.args(["run", "--help"]);
                OPENCODE_FLAGS
            }
        };
        let help = capture(command, None, self.probe_deadline(deadline))
            .await
            .map_err(|error| match error {
                Failure::Failed => Failure::Incompatible,
                other => other,
            })?;
        let help = String::from_utf8_lossy(&help);
        let available: HashSet<_> = help
            .split(|c: char| c.is_whitespace() || c == ',')
            .collect();
        if !flags.iter().all(|flag| available.contains(flag)) {
            return Err(Failure::Incompatible);
        }
        if cli == SearchCli::Codex {
            let mut features = self.model_command(cli, bin, cwd);
            features.args(["features", "list"]);
            let output = capture(features, None, self.probe_deadline(deadline)).await?;
            let output = String::from_utf8_lossy(&output);
            let names: HashSet<_> = output
                .lines()
                .filter_map(|line| line.split_whitespace().next())
                .collect();
            if ![
                "shell_tool",
                "plugins",
                "hooks",
                "skip_host_skill_discovery",
            ]
            .iter()
            .all(|name| names.contains(name))
            {
                return Err(Failure::Incompatible);
            }
        }
        Ok(())
    }

    pub(super) async fn run(
        &self,
        bin: &Binary,
        cwd: &Path,
        setting: &SearchModel,
        prompt: &str,
        deadline: Instant,
    ) -> Result<Vec<String>, Failure> {
        let mut command = self.model_command(setting.cli, bin, cwd);
        match setting.cli {
            SearchCli::Claude => {
                command.args([
                    "-p",
                    "--model",
                    &setting.model,
                    "--output-format",
                    "json",
                    "--no-session-persistence",
                    "--effort",
                    &setting.effort,
                    "--tools",
                    "",
                    "--setting-sources",
                    "",
                    "--strict-mcp-config",
                    "--mcp-config",
                    r#"{"mcpServers":{}}"#,
                    "--settings",
                    r#"{"disableAllHooks":true}"#,
                    "--system-prompt",
                    CLAUDE_SYSTEM,
                    "--disable-slash-commands",
                ]);
            }
            SearchCli::Codex => {
                command
                    .args(["exec", "-m", &setting.model, "-c"])
                    .arg(format!("model_reasoning_effort={}", setting.effort))
                    .args([
                        "-c",
                        "mcp_servers={}",
                        "-c",
                        r#"web_search="disabled""#,
                        "--disable",
                        "shell_tool",
                        "--disable",
                        "plugins",
                        "--disable",
                        "hooks",
                        "--disable",
                        "memories",
                        "--enable",
                        "skip_host_skill_discovery",
                        "--ephemeral",
                        "--ignore-user-config",
                        "--ignore-rules",
                        "-s",
                        "read-only",
                        "--skip-git-repo-check",
                        "--json",
                        "-",
                    ]);
            }
            SearchCli::Opencode => {
                command.args([
                    "run",
                    "--pure",
                    "--format",
                    "json",
                    "--variant",
                    &setting.effort,
                    "--title",
                    "Muya model search",
                    "-m",
                    &setting.model,
                ]);
            }
        }
        let output = capture(command, Some(prompt), deadline).await?;
        answer(setting.cli, &output).ok_or(Failure::InvalidAnswer)
    }

    async fn models(
        &self,
        cli: SearchCli,
        bin: &Binary,
        cwd: &Path,
        deadline: Instant,
    ) -> Result<Vec<String>, Failure> {
        if cli == SearchCli::Claude {
            return Ok(["haiku", "sonnet", "opus", "fable"]
                .map(String::from)
                .to_vec());
        }
        let mut command = self.model_command(cli, bin, cwd);
        match cli {
            SearchCli::Claude => unreachable!(),
            SearchCli::Codex => {
                command.args(["debug", "models"]);
                let models = codex_models(
                    &capture_with_limit(command, None, deadline, MODEL_LIST_LIMIT).await?,
                );
                if models.is_empty() {
                    Err(Failure::InvalidAnswer)
                } else {
                    Ok(models)
                }
            }
            SearchCli::Opencode => {
                command.arg("models");
                Ok(opencode_models(&capture(command, None, deadline).await?))
            }
        }
    }
}

struct ProcessGroup(Option<u32>);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            // process_group(0) below makes this child the leader; a negative pid targets only that group.
            unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
        }
    }
}

async fn capture(
    command: Command,
    input: Option<&str>,
    deadline: Instant,
) -> Result<Vec<u8>, Failure> {
    capture_with_limit(command, input, deadline, OUTPUT_LIMIT).await
}

async fn capture_with_limit(
    mut command: Command,
    input: Option<&str>,
    deadline: Instant,
    limit: u64,
) -> Result<Vec<u8>, Failure> {
    if deadline <= Instant::now() {
        return Err(Failure::Timeout);
    }
    command
        .kill_on_drop(true)
        .process_group(0)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().map_err(|_| Failure::Missing)?;
    let group = ProcessGroup(child.id());
    let mut stdout = child.stdout.take().ok_or(Failure::Failed)?.take(limit + 1);
    let mut stdin = child.stdin.take();
    let io = async {
        let write = async {
            if let (Some(mut pipe), Some(text)) = (stdin.take(), input) {
                // A fast failure can exit before reading stdin; its exit status is authoritative.
                if let Err(e) = pipe.write_all(text.as_bytes()).await {
                    if e.kind() != std::io::ErrorKind::BrokenPipe {
                        return Err(Failure::Failed);
                    }
                }
            }
            Ok(())
        };
        let read = async {
            let mut bytes = Vec::new();
            stdout
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| Failure::Failed)?;
            if bytes.len() as u64 > limit {
                Err(Failure::OutputLimit)
            } else {
                Ok(bytes)
            }
        };
        let wait = async { child.wait().await.map_err(|_| Failure::Failed) };
        let (_, bytes, status) = tokio::try_join!(write, read, wait)?;
        if status.success() {
            Ok(bytes)
        } else {
            Err(Failure::Failed)
        }
    };
    let result = tokio::time::timeout_at(deadline.into(), io)
        .await
        .unwrap_or(Err(Failure::Timeout));
    drop(group);
    if child.id().is_some() {
        let _ = tokio::time::timeout(Duration::from_millis(80), child.wait()).await;
    }
    result
}

pub(super) fn answer(cli: SearchCli, output: &[u8]) -> Option<Vec<String>> {
    let text = std::str::from_utf8(output).ok()?;
    let decoded;
    let reply = match cli {
        SearchCli::Claude => {
            decoded = serde_json::from_str::<Value>(text).ok()?;
            if decoded["is_error"] == true {
                return None;
            }
            decoded["result"].as_str()?
        }
        SearchCli::Codex | SearchCli::Opencode => {
            let mut parts = Vec::new();
            for event in text
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            {
                match (cli, event["type"].as_str()) {
                    (_, Some("error" | "turn.failed")) => return None,
                    (SearchCli::Codex, Some("item.completed"))
                        if event["item"]["type"] == "agent_message" =>
                    {
                        if let Some(s) = event["item"]["text"].as_str() {
                            parts.clear();
                            parts.push(s.to_owned());
                        }
                    }
                    (SearchCli::Opencode, Some("text")) => {
                        parts.push(event["part"]["text"].as_str()?.to_owned());
                    }
                    _ => {}
                }
            }
            decoded = Value::String(parts.concat());
            decoded.as_str()?
        }
    };
    // Some models add a Markdown fence around otherwise valid JSON.
    let reply = reply.trim();
    let reply = reply
        .strip_prefix("```json")
        .or_else(|| reply.strip_prefix("```"))
        .and_then(|body| body.strip_suffix("```"))
        .unwrap_or(reply);
    serde_json::from_str(reply).ok()
}

pub(super) fn codex_models(output: &[u8]) -> Vec<String> {
    let Ok(value) = serde_json::from_slice::<Value>(output) else {
        return Vec::new();
    };
    value["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["visibility"] == "list")
        .filter_map(|m| m["slug"].as_str().map(str::to_owned))
        .collect()
}

pub(super) fn opencode_models(output: &[u8]) -> Vec<String> {
    let mut seen = HashSet::new();
    String::from_utf8_lossy(output)
        .lines()
        .map(str::trim)
        .filter(|line| {
            line.split_once('/')
                .is_some_and(|(provider, model)| !provider.is_empty() && !model.is_empty())
        })
        .filter(|line| {
            line.bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || b"/._-:+".contains(&ch))
        })
        .filter(|line| seen.insert((*line).to_owned()))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn finds_capable_cli_via_login_shell_with_gui_environment() {
        let _lock = super::super::tests::PROCESS_TESTS.lock().await;
        let home = tempfile::tempdir().unwrap();
        let login_bin = home.path().join("login-bin");
        let stale_bin = home.path().join("stale-bin");
        let runtime_bin = home.path().join("runtime-bin");
        std::fs::create_dir(&runtime_bin).unwrap();
        let runtime = runtime_bin.join("fake-node");
        std::fs::write(&runtime, "#!/bin/sh\nexec /bin/sh \"$@\"\n").unwrap();
        std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
        for (dir, script) in [
            (&stale_bin, r#"#!/bin/sh
[ "$1" = --version ] && { echo 2.1.78; exit 0; }
exit 1
"#.to_owned()),
            (&login_bin, format!("#!/usr/bin/env fake-node\n[ \"$1\" = -p ] && [ \"$2\" = --output-format ] && printf '%s\\n' '{}'\n", CLAUDE_FLAGS.join(" "))),
        ] {
            std::fs::create_dir(dir).unwrap();
            let file = dir.join("claude");
            std::fs::write(&file, script).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut env = Environment::fixture(home.path(), Path::new(SYSTEM_PATH));
        let shell = home.path().join("login-shell");
        std::fs::write(
            &shell,
            format!(
                r#"#!/bin/sh
[ "$1" = -l ] && [ "$2" = -c ] || exit 1
export PATH="$HOME/stale-bin:$HOME/login-bin:$HOME/runtime-bin:{SYSTEM_PATH}"
exec /bin/sh -c "$3"
"#
            ),
        )
        .unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
        env.shell = Some(shell.into_os_string());
        let resolved = env
            .resolve(
                SearchCli::Claude,
                home.path(),
                Instant::now() + Duration::from_secs(12),
                false,
            )
            .await
            .unwrap();
        assert_eq!(resolved.0.file, login_bin.join("claude"));
        env.shell = None;
        env.path = stale_bin.into_os_string();
        let missing = env
            .resolve(
                SearchCli::Claude,
                home.path(),
                Instant::now() + Duration::from_secs(5),
                false,
            )
            .await;
        assert_eq!(missing, Err(Failure::Incompatible));
    }
}

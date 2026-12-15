use super::{
    bad_config, client_json, safe_read, write_edit, Client, ClientSource, Failure, Listing, Result,
    MIGRATION,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::AsyncReadExt;
use toml_edit::{DocumentMut, Item};

pub(in crate::gateway::downstream) fn toggle(
    home: &Path,
    source: &ClientSource,
    enabled: bool,
) -> Result<()> {
    let _guard = MIGRATION.lock().unwrap();
    let path = source.client.config(home);
    let prior = safe_read(&path)?
        .ok_or_else(|| Failure::new("not_found", "The client config was not found."))?;
    let keys = source.path()?;
    let updated = match source.client {
        Client::Claude => {
            return Err(Failure::bad(
                "Change this server's enabled state in Claude.",
            ))
        }
        Client::Opencode => {
            let mut keys = keys;
            keys.push("enabled");
            let previous = client_json::bool_at(&prior, &keys).map_err(Failure::bad)?;
            if previous.is_none() {
                return Err(Failure::bad("This opencode entry has no enabled flag."));
            }
            client_json::edit(&prior, &keys, Some(&json!(enabled))).map_err(Failure::bad)?
        }
        Client::Codex => {
            let mut doc = prior.parse::<DocumentMut>().map_err(|_| bad_config())?;
            let entry = doc
                .get_mut(source.client.table())
                .and_then(Item::as_table_like_mut)
                .and_then(|table| table.get_mut(&source.name))
                .and_then(Item::as_table_like_mut)
                .ok_or_else(bad_config)?;
            let mut value = toml_edit::Value::from(enabled);
            if let Some(old) = entry.get_mut("enabled") {
                let old = old.as_value_mut().ok_or_else(bad_config)?;
                *value.decor_mut() = old.decor().clone();
                *old = value;
            } else {
                entry.insert("enabled", Item::Value(value));
            }
            doc.to_string()
        }
    };
    write_edit(&path, &prior, &updated)
}

fn health_rows(text: &str) -> Vec<Value> {
    text.lines()
        .filter_map(|line| {
            let (name, trail) = line.trim().split_once(": ")?;
            let (_, status) = trail.rsplit_once(" - ")?;
            if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
                return None;
            }
            let status = status.to_ascii_lowercase();
            let value = if status.contains("needs authentication") {
                "needs_login"
            } else if status.contains("connected") && !status.contains("disconnected") {
                "connected"
            } else if status.contains("failed") {
                "failed"
            } else {
                return None;
            };
            Some(json!({"name":name,"status":value}))
        })
        .take(256)
        .collect()
}

async fn run(
    exe: &Path,
    path: &OsStr,
    home: &Path,
    cwd: &Path,
    args: &[&str],
    deadline: Duration,
) -> Option<String> {
    use super::super::process::ChildGroup;

    tokio::time::timeout(deadline, async {
        let child = tokio::process::Command::new(exe)
            .args(args)
            .env("HOME", home)
            .env("CLAUDE_CONFIG_DIR", home.join(".claude"))
            .env("PATH", path)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let mut group = ChildGroup {
            pid: child.id()?,
            child,
        };
        let mut output = Vec::new();
        let mut stdout = group.child.stdout.take()?.take(64 * 1024 + 1);
        stdout.read_to_end(&mut output).await.ok()?;
        if output.len() > 64 * 1024 || !group.child.wait().await.ok()?.success() {
            return None;
        }
        String::from_utf8(output).ok()
    })
    .await
    .ok()
    .flatten()
}

async fn cli(home: &Path, cwd: &Path) -> Option<(PathBuf, OsString)> {
    use super::super::process::login_path;

    let initial =
        std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin:/usr/sbin:/sbin".into());
    let login = login_path(home, &initial).await;
    let path = std::env::join_paths(
        std::env::split_paths(&initial).chain(login.iter().flat_map(std::env::split_paths)),
    )
    .ok()?;
    let candidates =
        crate::agents::claude_candidates_from(None, Some(path.clone()), Some(home.into()));
    tokio::time::timeout(Duration::from_secs(4), async {
        for candidate in candidates {
            let exe = PathBuf::from(candidate);
            if run(
                &exe,
                &path,
                home,
                cwd,
                &["mcp", "list", "--help"],
                Duration::from_secs(1),
            )
            .await
            .is_some()
            {
                return Some((exe, path));
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
}

async fn claude_health(home: &Path) -> Option<Value> {
    let config = safe_read(&Client::Claude.config(home)).ok().flatten()?;
    let config: Listing = serde_json::from_str(&config).ok()?;
    let neutral = tempfile::tempdir().ok()?;
    let (exe, path) = cli(home, neutral.path()).await?;
    let mut probes = tokio::task::JoinSet::new();
    let user = (!config.claude.is_empty()).then(|| {
        (
            None,
            neutral.path().to_owned(),
            config.claude.into_keys().collect::<BTreeSet<_>>(),
        )
    });
    // Claude's health command may start servers. Probe only projects Claude
    // already trusts, and cap the work for a single refresh.
    let projects = config
        .projects
        .into_iter()
        .filter(|(project, entry)| {
            let path = Path::new(project);
            entry.trusted && !entry.claude.is_empty() && path.is_absolute() && path.is_dir()
        })
        .take(4)
        .map(|(project, entry)| {
            let cwd = Path::new(&project).to_owned();
            (
                Some(project),
                cwd,
                entry.claude.into_keys().collect::<BTreeSet<_>>(),
            )
        });
    for (project, cwd, names) in user.into_iter().chain(projects) {
        let (exe, path, home) = (exe.clone(), path.clone(), home.to_owned());
        probes.spawn(async move {
            let output = run(
                &exe,
                &path,
                &home,
                &cwd,
                &["mcp", "list"],
                Duration::from_secs(4),
            )
            .await?;
            let rows = health_rows(&output);
            Some(
                rows.into_iter()
                    .filter_map(|mut row| {
                        if !row["name"]
                            .as_str()
                            .is_some_and(|name| names.contains(name))
                        {
                            return None;
                        }
                        if let Some(project) = &project {
                            row["project"] = json!(project);
                        }
                        Some(row)
                    })
                    .collect::<Vec<_>>(),
            )
        });
    }
    let mut available = false;
    let mut health = Vec::new();
    while let Some(result) = probes.join_next().await {
        if let Ok(Some(rows)) = result {
            available = true;
            health.extend(rows);
        }
    }
    Some(json!({"available":available,"health":health}))
}

pub(in crate::gateway::downstream) async fn health(home: &Path) -> Value {
    claude_health(home)
        .await
        .unwrap_or_else(|| json!({"available":false,"health":[]}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_health_contains_names_and_status_only() {
        let raw = "Checking MCP server health...\none: https://example.test/token - ✓ Connected\ntwo: ignored command - ! Needs authentication\nthree: other - ✗ Failed to connect";
        let rows = health_rows(raw);
        assert_eq!(
            rows,
            [
                json!({"name":"one","status":"connected"}),
                json!({"name":"two","status":"needs_login"}),
                json!({"name":"three","status":"failed"}),
            ]
        );
    }
}

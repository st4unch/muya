//! The narrow, read-only view of Resources offered to local MCP callers.

use super::model::{Item, Snapshot};
use serde::Deserialize;
use serde_json::{json, Value};
use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path};

const KINDS: [&str; 4] = ["agent", "skill", "hook", "plugin"];

/// A hook's program name or the path of its script. Anything else could be a command line, whose arguments never leave Muya.
fn hook_command(item: &Item) -> &str {
    let c = item.command.as_str();
    let name = !c.contains(|ch: char| ch == '/' || ch.is_whitespace());
    let path = !item.script.is_empty() && c.rsplit_once('/').is_some_and(|(_, last)| last == item.script);
    if name || path { c } else { "" }
}
const PROVIDERS: [&str; 4] = ["claude", "codex", "opencode", super::own::TOOL];
const MAX_DOCUMENT: u64 = 64 * 1024;
const MAX_RESULTS: usize = 50;

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Search {
    query: String,
    kind: Option<String>,
    provider: Option<String>,
    limit: Option<usize>,
    offset: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    id: String,
}

fn visible(item: &Item) -> bool {
    KINDS.contains(&item.kind.as_str())
}

fn summary(item: &Item) -> Value {
    let mut value = json!({
        "id": item.id,
        "kind": item.kind,
        "provider": item.tool,
        "name": item.name,
        "description": item.description,
        "origin": item.origin,
        "workspace": item.root,
        "state": item.state,
        "stale": item.stale,
        "plugin": item.plugin_id,
        "pluginScope": item.plugin_scope,
        "event": item.event,
    });
    if item.kind == "hook" {
        value["matcher"] = json!(item.matcher);
        value["command"] = json!(hook_command(item));
    }
    value
}

fn score(item: &Item, query: &str, terms: &[&str]) -> u16 {
    let name = item.name.to_lowercase();
    if name == query {
        return 10_000;
    }
    let description = item.description.to_lowercase();
    let context = format!(
        "{} {} {} {}",
        item.kind, item.tool, item.event, item.plugin_id
    )
    .to_lowercase();
    let hook = if item.kind == "hook" { format!("{} {}", item.matcher, hook_command(item)).to_lowercase() } else { String::new() };
    terms
        .iter()
        .map(|word| {
            if name.contains(word) {
                8
            } else if description.contains(word) || hook.contains(word) {
                3
            } else if context.contains(word) {
                1
            } else {
                0
            }
        })
        .sum()
}

pub fn search(snapshot: &Snapshot, args: Value) -> Result<Value, String> {
    let args: Search =
        serde_json::from_value(args).map_err(|e| format!("Invalid resource search: {e}"))?;
    if args.query.len() > 256 {
        return Err("Resource query is longer than 256 bytes.".into());
    }
    if args.kind.as_deref().is_some_and(|k| !KINDS.contains(&k)) {
        return Err("Resource kind must be agent, skill, hook or plugin.".into());
    }
    if args
        .provider
        .as_deref()
        .is_some_and(|p| !PROVIDERS.contains(&p))
    {
        return Err("Resource provider must be claude, codex, opencode or muya.".into());
    }
    let limit = args.limit.unwrap_or(15);
    if !(1..=MAX_RESULTS).contains(&limit) {
        return Err("Resource limit must be between 1 and 50.".into());
    }
    let query = args.query.trim().to_lowercase();
    let terms: Vec<_> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|term| !term.is_empty())
        .collect();
    let mut hits: Vec<_> = snapshot
        .items
        .iter()
        .filter(|item| visible(item))
        .filter(|item| args.kind.as_deref().is_none_or(|kind| kind == item.kind))
        .filter(|item| {
            args.provider
                .as_deref()
                .is_none_or(|provider| provider == item.tool)
        })
        .filter_map(|item| {
            let relevance = if query.is_empty() {
                0
            } else {
                score(item, &query, &terms)
            };
            (query.is_empty() || relevance > 0).then_some((relevance, item))
        })
        .collect();
    hits.sort_by(|(rank_a, a), (rank_b, b)| {
        rank_b
            .cmp(rank_a)
            .then_with(|| a.stale.cmp(&b.stale))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.id.cmp(&b.id))
    });
    let total = hits.len();
    let items: Vec<_> = hits
        .into_iter()
        .skip(args.offset)
        .take(limit)
        .map(|(_, item)| summary(item))
        .collect();
    let end = args.offset.saturating_add(items.len());
    Ok(json!({
        "items": items,
        "total": total,
        "nextOffset": (end < total).then_some(end),
        "generation": snapshot.generation,
    }))
}

pub fn read(snapshot: &Snapshot, args: Value) -> Result<Value, String> {
    let args: Selection =
        serde_json::from_value(args).map_err(|e| format!("Invalid resource selection: {e}"))?;
    let item = resolve(snapshot, &args.id)
        .ok_or("Resource not found. Search resources again and use an ID from the results.")?;
    let mut value = summary(item);
    match item.kind.as_str() {
        "skill" | "agent" => {
            let file = Path::new(&item.file);
            let markdown = file
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
            let codex_agent = item.kind == "agent"
                && item.tool == "codex"
                && file
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"));
            if markdown || codex_agent {
                if item.stale {
                    return Err(
                        "Resource scan is stale. Search again after Resources refreshes.".into(),
                    );
                }
                let document = read_document(file)?;
                let instructions = instructions(item, document)?;
                if let Some(instructions) = instructions {
                    value["document"] = json!(instructions);
                    value["documentPath"] = json!(item.file);
                }
            }
        }
        "hook" => {
            value["handlerType"] = json!(item.handler_type);
        }
        "plugin" => {
            let components: Vec<_> = snapshot
                .items
                .iter()
                .filter(|row| {
                    visible(row)
                        && row.kind != "plugin"
                        && row.tool == item.tool
                        && row.plugin_id == item.plugin_id
                        && row.root == item.root
                        && row.plugin_scope == item.plugin_scope
                })
                .take(MAX_RESULTS)
                .map(summary)
                .collect();
            value["components"] = json!(components);
        }
        _ => {}
    }
    Ok(json!({ "resource": value }))
}

pub(super) fn resolve<'a>(snapshot: &'a Snapshot, id: &str) -> Option<&'a Item> {
    snapshot
        .items
        .iter()
        .find(|item| visible(item) && item.id == id)
}

pub(super) fn instructions(item: &Item, document: String) -> Result<Option<String>, String> {
    Ok(
        if item.kind == "agent"
            && item.tool == "codex"
            && item.file.to_lowercase().ends_with(".toml")
        {
            #[derive(Deserialize)]
            struct CodexAgent {
                developer_instructions: Option<String>,
            }
            let agent: CodexAgent = toml_edit::de::from_str(&document)
                .map_err(|_| "Could not parse the Codex agent definition.")?;
            agent.developer_instructions
        } else if item.kind == "agent" {
            // Agents can embed MCP configuration in their YAML front matter.
            Some(markdown_body(&document).to_owned())
        } else {
            Some(document)
        },
    )
}

fn markdown_body(document: &str) -> &str {
    let mut lines = document.split_inclusive('\n');
    let Some(header) = lines.next().filter(|line| line.trim() == "---") else {
        return document;
    };
    let mut position = header.len();
    for line in lines {
        position += line.len();
        if line.trim() == "---" {
            return &document[position..];
        }
    }
    ""
}

pub(super) fn open_document(path: &Path) -> Result<File, String> {
    // HOME may use a system alias such as /var -> /private/var. Resolve that trusted
    // prefix only. Each remaining component must open without following a symlink.
    let home = std::env::var_os("HOME");
    let path = match home
        .as_deref()
        .and_then(|home| path.strip_prefix(home).ok().map(|rel| (home, rel)))
    {
        Some((home, rel)) => std::fs::canonicalize(home)
            .map_err(|_| "Resource source is unavailable.")?
            .join(rel),
        None => path.to_path_buf(),
    };
    open_regular(&path).map_err(|_| {
        "Resource source is unavailable or linked. Search again after Resources refreshes.".to_owned()
    })
}

fn read_document(path: &Path) -> Result<String, String> {
    let file = open_document(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_DOCUMENT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the resource document.")?;
    if bytes.len() as u64 > MAX_DOCUMENT {
        return Err("Resource document exceeds 64 KiB.".into());
    }
    String::from_utf8(bytes).map_err(|_| "Resource document is not UTF-8.".into())
}

// Walk the absolute inventory path using directory descriptors. This also rejects a path
// replaced with a symlink or a named pipe after the inventory scan.
fn open_regular(path: &Path) -> io::Result<File> {
    let mut parts = path.components().peekable();
    if parts.next() != Some(Component::RootDir) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut handle = File::open("/")?;
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let name = CString::new(name.as_bytes())?;
        let mut flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;
        if parts.peek().is_some() {
            flags |= libc::O_DIRECTORY;
        }
        // SAFETY: the directory FD is live and name is a terminated single component.
        let fd = unsafe { libc::openat(handle.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat returned a fresh owned descriptor.
        handle = unsafe { File::from_raw_fd(fd) };
    }
    if !handle.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(handle)
}

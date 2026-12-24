//! The installed skills in the form of the MCP Skills extension (`io.modelcontextprotocol/skills`, SEP-2640), for clients that load
//! skills from a server by themselves. Every other client uses the tools `search_resources`, `read_resource` and `load_resources`.
//!
//! Only skills that hold everywhere are listed: those of a project are loaded by the client that works in it.

use super::discovery::open_document;
use super::model::{Item, Snapshot};
use base64::Engine;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

const PAGE: usize = 40;
/// What the extension lets a server expect of every client.
const MAX_FILES: usize = 512;
const MAX_BYTES: u64 = 16 * 1024 * 1024;

type Failure = (i64, String);

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// The skill's folder as a URI. Two skills may share a name, so the id is part of it.
fn root(item: &Item, name: &str) -> String {
    format!("skill://{}/{}/{name}", item.tool, &hex(&Sha256::digest(&item.id))[..10])
}

/// Files by their path in the folder, sorted. Hidden ones, keys and links are not part of what is served. None = above the limits.
fn files(dir: &Path) -> Option<Vec<(String, PathBuf)>> {
    let (mut out, mut open, mut bytes) = (vec![], vec![(String::new(), dir.to_path_buf())], 0);
    while let Some((at, d)) = open.pop() {
        for e in std::fs::read_dir(d).ok()?.flatten() {
            let (Ok(kind), Ok(name)) = (e.file_type(), e.file_name().into_string()) else { continue };
            if name.starts_with('.') || super::load::is_private(&name) {
                continue;
            }
            let rel = format!("{at}{name}");
            if kind.is_dir() {
                open.push((format!("{rel}/"), e.path()));
            } else if kind.is_file() {
                bytes += e.metadata().ok()?.len();
                out.push((rel, e.path()));
            }
            if out.len() + open.len() > MAX_FILES || bytes > MAX_BYTES {
                return None;
            }
        }
    }
    out.sort();
    Some(out)
}

fn bytes(path: &Path) -> Option<Vec<u8>> {
    let mut b = vec![];
    open_document(path).ok()?.take(MAX_BYTES + 1).read_to_end(&mut b).ok()?;
    (b.len() as u64 <= MAX_BYTES).then_some(b)
}

/// The YAML head of a SKILL.md, as it was written.
pub(super) fn frontmatter(text: &str) -> Option<Map<String, Value>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n");
    let (head, _) = text.strip_prefix("---\n")?.split_once("\n---")?;
    let v: Map<String, Value> = serde_saphyr::from_str(head).ok()?;
    let name = v.get("name")?.as_str()?;
    let plain = !name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    (plain && v.get("description")?.is_string()).then_some(v)
}

fn dir(item: &Item) -> Option<&Path> {
    let p = Path::new(&item.file);
    (p.file_name()? == "SKILL.md").then_some(p.parent()?)
}

/// Whether the client has a skill of this name itself. That of a plugin is called `plugin:skill`.
fn has(s: &Snapshot, client: &str, name: &str) -> bool {
    s.items.iter().any(|o| o.tool == client && o.kind == "skill" && o.state == "active" && o.name.rsplit(':').next() == Some(name))
}

/// What the client does not have by itself (`client`: its provider name).
fn served<'a>(s: &'a Snapshot, client: &'a str) -> impl Iterator<Item = &'a Item> {
    s.items.iter().filter(move |i| i.kind == "skill" && i.state == "active" && !i.stale && i.root.is_empty() && i.tool != client && !(i.tool == super::own::TOOL && has(s, client, &i.name)))
}

/// A skill that does not follow the format of the extension has no entry.
fn entry(item: &Item) -> Option<Value> {
    let all = files(dir(item)?)?;
    let mut head = None;
    let mut list = vec![];
    for (rel, path) in all {
        let b = bytes(&path)?;
        if rel == "SKILL.md" {
            head = frontmatter(std::str::from_utf8(&b).ok()?);
        }
        list.push((rel, hex(&Sha256::digest(&b)), b.len()));
    }
    let head = head?;
    let root = root(item, head["name"].as_str()?);
    let files: Vec<Value> = list.into_iter().map(|(rel, d, n)| json!({"uri": format!("{root}/{}", escape(&rel)), "digest": format!("sha256:{d}"), "size": n})).collect();
    Some(json!({"uri": format!("{root}/SKILL.md"), "frontmatter": head, "resources": files}))
}

fn escape(rel: &str) -> String {
    rel.bytes().map(|b| if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn missing() -> Failure {
    (-32002, "There is no such skill or file.".into())
}

fn mime(rel: &str, text: bool) -> &'static str {
    match rel.rsplit('.').next().unwrap_or_default() {
        "md" => "text/markdown",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        _ if text => "text/plain",
        _ => "application/octet-stream",
    }
}

/// `skills/list`, `skills/get` and `resources/read`.
pub fn answer(s: &Snapshot, client: &str, method: &str, params: &Value) -> Result<Value, Failure> {
    let uri = params["uri"].as_str().unwrap_or_default();
    match method {
        "skills/list" => {
            let from: usize = match params["cursor"].as_str() {
                None => 0,
                Some(c) => c.parse().map_err(|_| (-32602, "Unknown cursor.".to_string()))?,
            };
            let mut items: Vec<&Item> = served(s, client).collect();
            items.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
            let skills: Vec<Value> = items.iter().skip(from).take(PAGE).filter_map(|i| entry(i)).collect();
            let mut out = json!({"resultType": "complete", "skills": skills, "ttlMs": 60000, "cacheScope": "private"});
            if from.saturating_add(PAGE) < items.len() {
                out["nextCursor"] = json!((from + PAGE).to_string());
            }
            Ok(out)
        }
        "skills/get" => {
            let skill = of(s, uri).and_then(entry).filter(|e| e["uri"] == uri).ok_or_else(missing)?;
            Ok(json!({"resultType": "complete", "skill": skill, "ttlMs": 60000, "cacheScope": "private"}))
        }
        "resources/read" => {
            let item = of(s, uri).ok_or_else(missing)?;
            let folder = dir(item).ok_or_else(missing)?;
            let head = bytes(&folder.join("SKILL.md")).and_then(|b| frontmatter(std::str::from_utf8(&b).ok()?)).ok_or_else(missing)?;
            let root = root(item, head["name"].as_str().unwrap_or_default());
            // Only what the entry lists: no path is ever built from the URI.
            let (rel, path) = files(folder).ok_or_else(missing)?.into_iter().find(|(rel, _)| uri == format!("{root}/{}", escape(rel))).ok_or_else(missing)?;
            let b = bytes(&path).ok_or_else(missing)?;
            let content = match String::from_utf8(b) {
                Ok(text) => json!({"uri": uri, "mimeType": mime(&rel, true), "text": text}),
                Err(e) => json!({"uri": uri, "mimeType": mime(&rel, false), "blob": base64::engine::general_purpose::STANDARD.encode(e.into_bytes())}),
            };
            Ok(json!({"resultType": "complete", "contents": [content], "ttlMs": 60000, "cacheScope": "private"}))
        }
        _ => Err((-32601, format!("method not found: {method}"))),
    }
}

fn of<'a>(s: &'a Snapshot, uri: &str) -> Option<&'a Item> {
    served(s, "").find(|i| uri.strip_prefix(root(i, "").as_str()).is_some())
}

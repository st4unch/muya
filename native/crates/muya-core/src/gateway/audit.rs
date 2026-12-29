//! The audit file family (PRD §6.1): `~/.claude/muya-audit/YYYY-MM-DD.jsonl`, one UTC day per file, directory 0700,
//! files 0600, appended one whole line at a time. Retention is applied on the first write of a day: files older
//! than 30 days go, then the oldest dated files until the directory fits 50 MB. Only names of the form
//! `YYYY-MM-DD.jsonl` are ever deleted, and the file name comes from the clock alone, never from a request.
//! No thread, no timer: everything runs inside the caller's write.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde_json::Value;

pub const KEEP_DAYS: i64 = 30;
pub const CAP_BYTES: u64 = 50 * 1024 * 1024;

/// The effective size of a file, given its name and its real length. Production returns the real length; a test
/// injects larger numbers without writing megabytes.
pub type SizeOf<'a> = &'a dyn Fn(&str, u64) -> u64;

pub fn audit_dir() -> PathBuf {
    crate::schedules::claude_dir().join("muya-audit")
}

/// `YYYY-MM-DD.jsonl` → its day; anything else is not ours and is never touched.
fn day_of(name: &str) -> Option<NaiveDate> {
    let stem = name.strip_suffix(".jsonl")?;
    if stem.len() != 10 {
        return None;
    }
    NaiveDate::parse_from_str(stem, "%Y-%m-%d").ok()
}

fn file_name(day: NaiveDate) -> String {
    format!("{}.jsonl", day.format("%Y-%m-%d"))
}

fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => Ok(()),
        Err(e) => Err(e),
    }
}

/// Retention. `today` is the day of the write; nothing dated today is deleted.
fn prune(dir: &Path, today: NaiveDate, cap: u64, size_of: SizeOf) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut total = 0u64;
    let mut dated: Vec<(NaiveDate, String, u64)> = Vec::new();
    for e in rd.flatten() {
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let size = size_of(&name, meta.len());
        total += size;
        if let Some(day) = day_of(&name) {
            dated.push((day, name, size));
        }
    }
    dated.sort();
    let oldest_kept = today - Duration::days(KEEP_DAYS);
    let mut remain = Vec::new();
    for (day, name, size) in dated {
        if day < oldest_kept && day != today && std::fs::remove_file(dir.join(&name)).is_ok() {
            total = total.saturating_sub(size);
        } else {
            remain.push((day, name, size));
        }
    }
    for (day, name, size) in remain {
        if total <= cap {
            break;
        }
        if day != today && std::fs::remove_file(dir.join(&name)).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

fn pruned_days() -> &'static Mutex<HashMap<PathBuf, NaiveDate>> {
    static DAYS: OnceLock<Mutex<HashMap<PathBuf, NaiveDate>>> = OnceLock::new();
    DAYS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Append one line to the file of `now`'s UTC day under `dir`. `false` when nothing was written.
pub fn append_at(dir: &Path, now: DateTime<Utc>, line: &str, cap: u64, size_of: SizeOf) -> bool {
    if ensure_dir(dir).is_err() {
        return false;
    }
    let today = now.date_naive();
    // Serialize the size check and append across the broker's audit writers.
    let Ok(mut days) = pruned_days().lock() else { return false; };
    if days.insert(dir.to_path_buf(), today) != Some(today) {
        prune(dir, today, cap, size_of);
    }
    let name = file_name(today);
    let path = dir.join(&name);
    let total = std::fs::read_dir(dir).ok().into_iter().flatten().flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            day_of(name)?;
            let metadata = entry.metadata().ok()?;
            metadata.is_file().then(|| size_of(name, metadata.len()))
        })
        .fold(0u64, u64::saturating_add);
    if total.saturating_add(line.len() as u64 + 1) > cap {
        return false;
    }
    let mut buf = Vec::with_capacity(line.len() + 1);
    buf.extend_from_slice(line.as_bytes());
    buf.push(b'\n');
    // O_NOFOLLOW: a planted symlink under the audit directory is not followed. One write_all, so a line is whole.
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .and_then(|mut f| f.write_all(&buf))
        .is_ok()
}

/// Byte budget of one `tail` call in production, shared by all files it opens.
pub const TAIL_BUDGET: u64 = 256 * 1024;
/// A line longer than this is skipped, not parsed.
const MAX_LINE: usize = 8 * 1024;
const TAIL_KEYS: [&str; 6] = ["ts", "session", "sessionVerified", "via", "tool", "outcome"];

/// The newest `limit` records, newest first, as objects with the six fields the card shows (never the argument
/// summary). Dated files are read newest first, each from its end, within one shared `max_bytes`; the leading line of a
/// cut read is dropped. Lines that do not parse or are over 8 KiB are skipped. A missing or unreadable directory is
/// an empty list. Only names that pass `day_of` are opened, as regular files, never through a symlink.
pub fn tail(dir: &Path, limit: usize, max_bytes: u64) -> Vec<Value> {
    read_recent(dir, limit, max_bytes, |record| {
        if record.get("managed_by").is_some() { return None; }
        Some(Value::Object(TAIL_KEYS.iter().map(|key| {
            (key.to_string(), record.get(*key).cloned().unwrap_or(Value::Null))
        }).collect()))
    })
}

const PREVIEW_COUNT: usize = 128;
const PREVIEW_CHARS: usize = 240;

fn previews() -> &'static Mutex<VecDeque<(String, String)>> {
    static PREVIEWS: OnceLock<Mutex<VecDeque<(String, String)>>> = OnceLock::new();
    PREVIEWS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn remember_preview(record: &mut Value, request: &Value, timestamp: &str) {
    if record["server"] == "muya" || record["via"] != "run_tool" {
        return;
    }
    let Some(preview) = request["resultPreview"].as_str() else { return; };
    let preview: String = preview.chars()
        .filter(|character| !character.is_control() || *character == '\n')
        .take(PREVIEW_CHARS).collect();
    if preview.is_empty() {
        return;
    }
    static ORDER: AtomicU64 = AtomicU64::new(0);
    let key = format!("{timestamp}-{}", ORDER.fetch_add(1, Ordering::Relaxed));
    if let Ok(mut items) = previews().lock() {
        if items.len() == PREVIEW_COUNT {
            items.pop_front();
        }
        items.push_back((key.clone(), preview));
        record["previewId"] = serde_json::json!(key);
    }
}

/// Operator-only filtering over recent audit files. Protect the UI response
/// with a byte and record budget; the original card keeps its six-field shape.
pub fn query(dir: &Path, filters: &Value, limit: usize) -> Vec<Value> {
    const FILTERS: &[&str] = &["server", "tool", "session", "outcome"];
    const EXTRA: &[&str] = &["server", "client", "durationMs", "argsSummary", "schemaMismatch", "resultBytes", "managed_by", "decision", "canonicalTool"];
    read_recent(dir, limit.min(100), 2 * 1024 * 1024, |record| {
        if !FILTERS.iter().all(|key| {
            filters.get(key).and_then(Value::as_str)
                .is_none_or(|value| record.get(*key).and_then(Value::as_str) == Some(value))
        }) {
            return None;
        }
        let mut row: serde_json::Map<String, Value> = TAIL_KEYS.iter().chain(EXTRA).filter_map(|key| {
            record.get(*key).cloned().map(|value| (key.to_string(), value))
        }).collect();
        if let Some(key) = record.get("previewId").and_then(Value::as_str) {
            if let Ok(items) = previews().lock() {
                if let Some((_, preview)) = items.iter().find(|(id, _)| id == key) {
                    row.insert("resultPreview".into(), serde_json::json!(preview));
                }
            }
        }
        Some(Value::Object(row))
    })
}

fn read_recent(
    dir: &Path,
    limit: usize,
    max_bytes: u64,
    record: impl Fn(&serde_json::Map<String, Value>) -> Option<Value>,
) -> Vec<Value> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut days: Vec<(NaiveDate, PathBuf)> = rd
        .flatten()
        .filter_map(|e| day_of(&e.file_name().to_string_lossy()).map(|d| (d, e.path())))
        .collect();
    days.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out = Vec::new();
    let mut budget = max_bytes;
    for (_, path) in days {
        if out.len() >= limit || budget == 0 {
            break;
        }
        let Ok(mut f) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path) else { continue };
        let Ok(meta) = f.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let n = meta.len().min(budget);
        budget -= n;
        let cut = n < meta.len();
        let mut buf = Vec::with_capacity(n as usize);
        if f.seek(SeekFrom::Start(meta.len() - n)).is_err() || f.take(n).read_to_end(&mut buf).is_err() {
            continue;
        }
        let mut lines = buf.split(|b| *b == b'\n');
        if cut {
            lines.next();
        }
        let lines: Vec<&[u8]> = lines.collect();
        for line in lines.into_iter().rev() {
            if out.len() >= limit {
                break;
            }
            if line.is_empty() || line.len() > MAX_LINE {
                continue;
            }
            let Ok(Value::Object(rec)) = serde_json::from_slice::<Value>(line) else { continue };
            if let Some(value) = record(&rec) { out.push(value); }
        }
    }
    out
}

/// One debug-log line per outage, not one per record.
fn note_failure(failed: bool) {
    static LATCH: AtomicBool = AtomicBool::new(false);
    if !failed {
        LATCH.store(false, Ordering::Relaxed);
    } else if !LATCH.swap(true, Ordering::Relaxed) {
        crate::debuglog::log("[gateway] audit record not written (directory or file not writable, or at its size cap)");
    }
}

/// Sanitize and write one record now. Never panics, never reports more than a bool.
pub fn record_now(req: &Value, session: &str, search: Option<Value>) -> bool {
    let now = Utc::now();
    let ts = now.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let mut record = super::sanitize(req, session, &ts);
    remember_preview(&mut record, req, &ts);
    if let Some(search) = search {
        record["search"] = search;
    }
    let line = record.to_string();
    let ok = append_at(&audit_dir(), now, &line, CAP_BYTES, &|_, len| len);
    note_failure(!ok);
    ok
}

pub(super) fn record_hook(req: &Value, session: &str) -> bool {
    let (Some(client @ ("claude" | "codex")), Some(server), Some(tool)) =
        (req["client"].as_str(), req["server"].as_str(), req["tool"].as_str()) else { return false; };
    if !super::is_name(server) || !super::is_name(tool)
        || matches!(server, "muya" | "muya-mcp" | "muya-ssh-mcp") {
        return false;
    }
    let now = Utc::now();
    let row = serde_json::json!({
        "v":1,"ts":now.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        "session":session,"sessionVerified":!session.is_empty(),
        "client":client,"managed_by":client,"server":server,"tool":tool,"via":"PostToolUse",
        "decision":"allow","outcome":if req["outcome"] == "tool_error" {"tool_error"} else {"ok"},
        "durationMs":req["durationMs"].as_u64().filter(|duration| *duration <= 24 * 60 * 60 * 1000)
    });
    let ok = append_at(&audit_dir(), now, &row.to_string(), CAP_BYTES, &|_, len| len);
    note_failure(!ok);
    ok
}

/// One record of an agent adding or removing a gateway server, written to `dir`. `session` is the caller the broker
/// bound, `server` a validated name; nothing from the definition (no URL, command, vault name or value) is kept
/// beyond the auth method; an update adds the NAMES of the fields it changed.
pub fn record_agent_server(dir: &Path, tool: &str, server: &str, session: &str, outcome: &str, auth: &str, fields: &[&str]) -> bool {
    let now = Utc::now();
    let mut row = serde_json::json!({
        "v": 1, "ts": now.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        "session": session, "sessionVerified": !session.is_empty(),
        "server": server, "tool": tool, "via": "agent_server", "decision": "allow",
        "outcome": outcome, "auth": auth,
    });
    if !fields.is_empty() {
        row["changed"] = serde_json::json!(fields);
    }
    let ok = append_at(dir, now, &row.to_string(), CAP_BYTES, &|_, len| len);
    note_failure(!ok);
    ok
}

/// One change of a model provider (docs/prd-agent-model-providers.md §9): names only, never an address, key, header
/// value or note. `session` is the proposer's, `key_from` whether a Password Store entry was copied.
pub fn record_model_provider(dir: &Path, action: &str, provider: &str, fields: &[&str], session: &str, key_from: bool) -> bool {
    let now = Utc::now();
    let row = serde_json::json!({
        "v": 1, "ts": now.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        "session": session, "sessionVerified": !session.is_empty(),
        "via": "model_provider", "tool": format!("model_provider.{action}"), "outcome": "ok",
        "provider": provider, "changed": fields, "keyFrom": key_from,
    });
    let ok = append_at(dir, now, &row.to_string(), CAP_BYTES, &|_, len| len);
    note_failure(!ok);
    ok
}

/// An agent adding a model provider on its own (docs/prd-autonomous-model-providers.md §7.3): here the entry's name and the
/// server are kept, so that the operator can tell which key went where. Never the value.
pub fn record_model_provider_attempt(dir: &Path, action: &str, provider: &str, session: &str, entry: &str, server: &str) -> bool {
    let now = Utc::now();
    let row = serde_json::json!({
        "v": 1, "ts": now.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        "session": session, "sessionVerified": !session.is_empty(),
        "via": "model_provider", "tool": format!("model_provider.{action}"), "outcome": if action == "attempt_failed" { "failed" } else { "ok" },
        "provider": provider, "entry": entry, "server": server,
    });
    let ok = append_at(dir, now, &row.to_string(), CAP_BYTES, &|_, len| len);
    note_failure(!ok);
    ok
}

/// A standing approval: saved, removed, or used. `rule` is its id; never a value or an entry name.
pub(crate) fn record_rule(dir: &Path, tool: &str, server: &str, session: &str, rule: &str) {
    let now = Utc::now();
    let row = serde_json::json!({
        "v": 1, "ts": now.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        "session": session, "sessionVerified": !session.is_empty(),
        "server": server, "tool": tool, "via": "agent_server", "decision": "allow", "outcome": "ok", "rule": rule,
    });
    note_failure(!append_at(dir, now, &row.to_string(), CAP_BYTES, &|_, len| len));
}

pub(super) fn record_gateway_event(event: &str, fields: &Value) {
    let now = Utc::now();
    let mut record = fields.clone();
    record["v"] = serde_json::json!(1);
    record["ts"] = serde_json::json!(now.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string());
    record["via"] = serde_json::json!(event);
    record["outcome"] = serde_json::json!("ok");
    record["session"] = serde_json::json!("");
    let ok = append_at(&audit_dir(), now, &record.to_string(), CAP_BYTES, &|_, len| len);
    note_failure(!ok);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(y: i32, m: u32, d: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, 12, 0, 0).unwrap()
    }

    fn put(dir: &Path, name: &str) {
        std::fs::write(dir.join(name), "{}\n").unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn tail_reads_newest_first_within_a_byte_budget() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("a");
        std::fs::create_dir_all(&dir).unwrap();
        let rec = |ts: &str| format!(r#"{{"v":1,"ts":"{ts}","session":"s","sessionVerified":true,"via":"run_tool","tool":"ssh_run","outcome":"ok","argsSummary":{{}}}}"#);
        let d8: Vec<String> = ["01", "02", "03"].iter().map(|h| rec(&format!("2026-12-08T{h}:00:00.000Z"))).collect();
        std::fs::write(dir.join("2026-12-08.jsonl"), d8.join("\n") + "\n").unwrap();
        let big = format!(r#"{{"x":"{}"}}"#, "a".repeat(9 * 1024));
        let d9 = [rec("2026-12-09T08:00:00.000Z"), "not json {".to_string(), rec("2026-12-09T09:00:00.000Z"), big, rec("2026-12-09T10:00:00.000Z")];
        std::fs::write(dir.join("2026-12-09.jsonl"), d9.join("\n")).unwrap(); // no trailing newline
        let ts = |v: &[Value]| v.iter().map(|r| r["ts"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let got = tail(&dir, 4, 256 * 1024);
        assert_eq!(ts(&got), ["2026-12-09T10:00:00.000Z", "2026-12-09T09:00:00.000Z", "2026-12-09T08:00:00.000Z", "2026-12-08T03:00:00.000Z"]);
        for r in &got {
            let mut keys: Vec<&str> = r.as_object().unwrap().keys().map(String::as_str).collect();
            keys.sort();
            assert_eq!(keys, ["outcome", "session", "sessionVerified", "tool", "ts", "via"]);
        }
        assert_eq!(ts(&tail(&dir, 4, 300)), ["2026-12-09T10:00:00.000Z"]);
        assert!(tail(&t.path().join("missing"), 4, 300).is_empty());
    }

    /// The Tools tab's Activity list shows which tool an alias stood for and a deny: the query must carry both.
    #[test]
    fn query_carries_the_canonical_tool_and_the_decision() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("a");
        std::fs::create_dir_all(&dir).unwrap();
        let line = r#"{"v":1,"ts":"2026-12-09T08:00:00.000Z","session":"s","sessionVerified":true,"via":"test","tool":"look","outcome":"approval_denied","server":"loc","decision":"deny","canonicalTool":"loc.inspect_fixture","secret":"SENTINEL"}"#;
        std::fs::write(dir.join("2026-12-09.jsonl"), line.to_string() + "\n").unwrap();
        let rows = query(&dir, &serde_json::json!({"server": "loc"}), 10);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["decision"], "deny");
        assert_eq!(rows[0]["canonicalTool"], "loc.inspect_fixture");
        assert!(rows[0].get("secret").is_none(), "only the known fields are returned");
    }

    #[test]
    fn audit_rotation_drops_old_and_caps_size() {
        let real = |_: &str, len: u64| len;
        // Age: 31 days back goes, 30 days back stays, a foreign file stays, the first write of the day does it.
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("a");
        std::fs::create_dir_all(&dir).unwrap();
        let now = at(2026, 12, 10);
        put(&dir, "2026-11-09.jsonl"); // 31 days back
        put(&dir, "2026-11-10.jsonl"); // 30 days back
        put(&dir, "notes.txt");
        assert!(append_at(&dir, now, "{\"a\":1}", CAP_BYTES, &real));
        assert_eq!(names(&dir), ["2026-11-10.jsonl", "2026-12-10.jsonl", "notes.txt"]);

        // Size: with each file injected as 20 MB the oldest dated files go until the sum is at most 50 MB.
        let dir = t.path().join("b");
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["2026-12-05.jsonl", "2026-12-06.jsonl", "2026-12-07.jsonl", "2026-12-08.jsonl", "notes.txt"] {
            put(&dir, n);
        }
        let big = |_: &str, _: u64| 20 * 1024 * 1024;
        assert!(append_at(&dir, now, "{}", CAP_BYTES, &big));
        // 5 files x 20 MB = 100 MB: the three oldest dated files go (to 40 MB), then it fits.
        assert_eq!(names(&dir), ["2026-12-08.jsonl", "2026-12-10.jsonl", "notes.txt"]);

        // Today's file is never deleted, and when it alone is at the cap the record is dropped.
        let dir = t.path().join("c");
        std::fs::create_dir_all(&dir).unwrap();
        put(&dir, "2026-12-10.jsonl");
        let full = |name: &str, len: u64| if name == "2026-12-10.jsonl" { CAP_BYTES } else { len };
        assert!(!append_at(&dir, now, "{}", CAP_BYTES, &full));
        assert!(names(&dir).contains(&"2026-12-10.jsonl".to_string()));
    }

    #[test]
    fn modes_and_whole_lines() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("audit");
        assert!(append_at(&dir, at(2026, 1, 2), "{\"x\":1}", CAP_BYTES, &|_, l| l));
        assert!(append_at(&dir, at(2026, 1, 2), "{\"x\":2}", CAP_BYTES, &|_, l| l));
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        let f = dir.join("2026-01-02.jsonl");
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_to_string(f).unwrap(), "{\"x\":1}\n{\"x\":2}\n");
    }

    #[test]
    fn sanitizer_keeps_the_nested_tool_id_without_repairing_invalid_ids() {
        let req = |id| serde_json::json!({"id":id,"via":"run_tool","outcome":"transport_error"});
        let good = super::super::sanitize(&req("hub::Tracker/path::read.one"), "caller", "T");
        assert_eq!(good["server"], "hub");
        assert_eq!(good["tool"], "Tracker/path::read.one");
        assert_eq!(good["outcome"], "transport_error");
        let bad = super::super::sanitize(&req("hub::mal formed"), "caller", "T");
        assert_eq!(bad["tool"], "");
    }

    #[test]
    fn sanitizer_keeps_only_the_whitelist() {
        let req = serde_json::json!({
            "op": "gw.record", "id": "muya.ssh run!", "via": "run_tool", "client": "evil", "outcome": "ok",
            "durationMs": 12, "extra": "SENTINEL-7f3a9c",
            "argsSummary": {"k": {"type": "string", "len": 3, "value": "SENTINEL-7f3a9c"}, "bad key!": {"type": "string"}},
            "unknownArgCount": "SENTINEL-7f3a9c", "schemaMismatch": ["alias", "bad key!", 5, {"v": "SENTINEL-7f3a9c"}]
        });
        let rec = super::super::sanitize(&req, "", "T");
        let text = rec.to_string();
        assert!(!text.contains("SENTINEL") && !text.contains("bad key") && !text.contains("extra"), "{text}");
        assert_eq!(rec["client"], "unknown");
        assert_eq!(rec["tool"], "sshrun");
        assert_eq!(rec["unknownArgCount"], 0);
        assert_eq!(rec["schemaMismatch"], serde_json::json!(["alias"]));
        assert_eq!(rec["argsSummary"], serde_json::json!({"k": {"type": "string", "len": 3}}));
        let none = super::super::sanitize(&serde_json::json!({"schemaMismatch": "SENTINEL-7f3a9c"}), "", "T");
        assert_eq!(none["schemaMismatch"], serde_json::json!([]));
    }
}

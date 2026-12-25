//! Search in the conversations of Claude Code, Codex and OpenCode (docs/prd-history-search.md). The files are read each time and
//! never changed; what a file answered is kept in memory until it changes. Nothing is stored on disk.
use crate::sessions::SessionRef;
use memchr::memmem::Finder;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

const FILE_CAP: u64 = 512 * 1024 * 1024;
const MAX_SESSIONS: usize = 200;
const PASSAGES: usize = 3;
const AROUND_HIT: usize = 70;
const MAX_TERMS: usize = 24;
const CACHED: usize = 50_000;

// ── Letters that count as equal ──────────────────────────────────────────────

fn fold_char(c: char) -> ([u8; 8], u8) {
    use unicode_normalization::UnicodeNormalization;
    let (mut b, mut n) = ([0u8; 8], 0usize);
    for d in std::iter::once(c).nfd().flat_map(char::to_lowercase).nfd() {
        // The marks over and under letters; the dotless i is the i of capital I.
        let d = match d {
            '\u{300}'..='\u{36f}' => continue,
            'ı' => 'i',
            d => d,
        };
        if n + d.len_utf8() <= b.len() {
            n += d.encode_utf8(&mut b[n..]).len();
        }
    }
    (b, n as u8)
}

/// Letters below U+0800, which UTF-8 writes with two bytes: Latin, Greek, Cyrillic and others.
static FOLDED: LazyLock<Vec<([u8; 8], u8)>> = LazyLock::new(|| (0..0x800u32).map(|c| char::from_u32(c).map_or(([0; 8], 0), fold_char)).collect());

/// Appends `s` in lower case and without accents. `at` gets, for each byte written, where it comes from in `s`.
fn fold(s: &[u8], out: &mut Vec<u8>, mut at: Option<&mut Vec<u32>>) {
    let mut i = 0;
    while i < s.len() {
        let plain = s[i..].iter().position(|b| *b >= 0x80).unwrap_or(s.len() - i);
        if plain > 0 {
            let from = out.len();
            out.extend_from_slice(&s[i..i + plain]);
            out[from..].make_ascii_lowercase();
            if let Some(at) = &mut at {
                at.extend(i as u32..(i + plain) as u32);
            }
            i += plain;
            continue;
        }
        let len = match s[i] { 0xc2..=0xdf => 2, 0xe0..=0xef => 3, 0xf0..=0xf4 => 4, _ => 1 }.min(s.len() - i);
        let from = out.len();
        let c = match s[i..i + len] {
            [a, b] => Some(u32::from(a & 0x1f) << 6 | u32::from(b & 0x3f)).filter(|_| b & 0xc0 == 0x80),
            [a, b, c] => Some(u32::from(a & 0xf) << 12 | u32::from(b & 0x3f) << 6 | u32::from(c & 0x3f)).filter(|c| (0x1e00..0x2000).contains(c)),
            _ => None,
        };
        match c {
            Some(c) if c < 0x800 => { let (b, n) = &FOLDED[c as usize]; out.extend_from_slice(&b[..*n as usize]) }
            Some(c) => { let (b, n) = char::from_u32(c).map_or(([0; 8], 0), fold_char); out.extend_from_slice(&b[..n as usize]) }
            None => out.extend_from_slice(&s[i..i + len]),
        }
        if let Some(at) = &mut at {
            at.extend(std::iter::repeat_n(i as u32, out.len() - from));
        }
        i += len;
    }
}

fn folded(s: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(s.len());
    fold(s.as_bytes(), &mut v, None);
    v
}

// ── The query ────────────────────────────────────────────────────────────────

/// All of these must occur. A phrase holds single spaces.
struct Query {
    terms: Vec<Finder<'static>>,
    lens: Vec<usize>,
    /// For each term, a word of it as it stands in a line of JSON.
    raw: Vec<Finder<'static>>,
    /// All terms in the order they were typed; `None` for a single one.
    whole: Option<Finder<'static>>,
    key: String,
}

fn terms(q: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, part) in q.split(['"', '“', '”']).enumerate() {
        if i % 2 == 1 {
            out.push(part.split_whitespace().collect::<Vec<_>>().join(" "));
        } else {
            out.extend(part.split_whitespace().map(str::to_owned));
        }
    }
    let mut out: Vec<String> = out.iter().map(|t| String::from_utf8_lossy(&folded(t)).into_owned()).filter(|t| !t.is_empty()).collect();
    // A single letter is in every conversation.
    if out.iter().any(|t| t.chars().count() > 1) {
        out.retain(|t| t.chars().count() > 1);
    } else {
        out.clear();
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|t| seen.insert(t.clone()));
    out.truncate(MAX_TERMS);
    out
}

impl Query {
    fn new(q: &str) -> Option<Self> {
        let t = terms(q);
        if t.is_empty() {
            return None;
        }
        let f = |s: &str| Finder::new(s.as_bytes()).into_owned();
        let raw = t.iter().map(|t| {
            let word = t.split(' ').max_by_key(|w| w.len()).unwrap_or(t);
            let json = serde_json::to_string(word).unwrap_or_default();
            f(json.get(1..json.len().saturating_sub(1)).unwrap_or(word))
        });
        Some(Self { raw: raw.collect(), whole: (t.len() > 1).then(|| f(&t.join(" "))), key: t.join("\u{1}"), lens: t.iter().map(String::len).collect(), terms: t.iter().map(|t| f(t)).collect() })
    }

    fn all(&self) -> u32 {
        (1 << self.terms.len()) - 1
    }

    fn in_text(&self, text: &[u8]) -> u32 {
        self.terms.iter().enumerate().filter(|(_, f)| f.find(text).is_some()).fold(0, |m, (i, _)| m | 1 << i)
    }
}

/// Text in one line, so that a phrase is found across a line break.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ── Messages of the three programs ───────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    Tool,
}

struct Message {
    role: Role,
    at: Option<i64>,
    text: String,
}

fn time_of(v: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(v["timestamp"].as_str()?).ok().map(|t| t.timestamp_millis())
}

/// Every text in a value: the input of a tool, or what it answered.
fn strings(v: &Value, out: &mut String) {
    match v {
        // Pictures.
        Value::String(s) if s.len() > 4096 && !s.contains([' ', '\n']) => {}
        Value::String(s) => { out.push_str(s); out.push('\n') }
        Value::Array(a) => a.iter().for_each(|v| strings(v, out)),
        Value::Object(o) => o.iter().filter(|(k, _)| !matches!(k.as_str(), "type" | "id" | "tool_use_id" | "signature" | "media_type")).for_each(|(_, v)| strings(v, out)),
        _ => {}
    }
}

fn claude_messages(v: &Value) -> Vec<Message> {
    let role = match v["type"].as_str() {
        Some("user") => Role::User,
        Some("assistant") => Role::Assistant,
        _ => return vec![],
    };
    if v["isMeta"] == true || v["isCompactSummary"] == true {
        return vec![];
    }
    let (mut said, mut tool) = (String::new(), String::new());
    match &v["message"]["content"] {
        Value::String(s) => said.push_str(s),
        Value::Array(blocks) => for b in blocks {
            match b["type"].as_str() {
                Some("text") => { said.push_str(b["text"].as_str().unwrap_or_default()); said.push('\n') }
                Some("tool_use") => strings(&b["input"], &mut tool),
                Some("tool_result") => strings(&b["content"], &mut tool),
                _ => {}
            }
        },
        _ => {}
    }
    both(role, said, tool, time_of(v))
}

fn both(role: Role, said: String, tool: String, at: Option<i64>) -> Vec<Message> {
    [(role, said), (Role::Tool, tool)].into_iter().filter(|(_, t)| !t.trim().is_empty()).map(|(role, text)| Message { role, at, text }).collect()
}

fn codex_messages(v: &Value) -> Vec<Message> {
    let p = &v["payload"];
    if v["type"] != "response_item" {
        return vec![];
    }
    let (mut said, mut tool, mut role) = (String::new(), String::new(), Role::Tool);
    match p["type"].as_str() {
        Some("message") => {
            role = match p["role"].as_str() {
                Some("user") => Role::User,
                Some("assistant") => Role::Assistant,
                _ => return vec![],
            };
            for t in p["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()) {
                // Codex writes the instructions it adds itself as if the user had said them.
                if role == Role::User && ["<environment_context>", "<user_instructions>", "# AGENTS.md instructions", "<permissions", "<skills_"].iter().any(|s| t.trim_start().starts_with(s)) {
                    continue;
                }
                said.push_str(t);
                said.push('\n');
            }
        }
        Some("function_call") => strings(&p["arguments"], &mut tool),
        Some("custom_tool_call") => strings(&p["input"], &mut tool),
        Some("local_shell_call") => strings(&p["action"], &mut tool),
        Some("function_call_output" | "custom_tool_call_output") => strings(&p["output"], &mut tool),
        _ => {}
    }
    both(role, said, tool, time_of(v))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Agent {
    Claude,
    Codex,
    Opencode,
}

impl Agent {
    fn name(self) -> &'static str {
        match self { Self::Claude => "claude", Self::Codex => "codex", Self::Opencode => "opencode" }
    }
    fn of(s: Option<&str>) -> Option<Self> {
        match s { None | Some("" | "claude") => Some(Self::Claude), Some("codex") => Some(Self::Codex), Some("opencode") => Some(Self::Opencode), _ => None }
    }
    fn messages(self, line: &[u8]) -> Vec<Message> {
        let Ok(v) = serde_json::from_slice::<Value>(line) else { return vec![] };
        if self == Self::Codex { codex_messages(&v) } else { claude_messages(&v) }
    }
}

// ── OpenCode's database ──────────────────────────────────────────────────────

struct Stored {
    number: u64,
    message: Message,
}

#[derive(Debug, Clone, Default)]
struct Origin {
    cwd: String,
    name: Option<String>,
    changed: Option<i64>,
    /// Started by another conversation, whose results are what counts.
    helper: bool,
}

#[derive(Default)]
struct Database {
    talks: HashMap<String, Vec<Stored>>,
    origins: HashMap<String, Origin>,
}

/// Since 2.x in `session_message`. What was said before that is only in `message` and `part`.
const OPENCODE_NEW: &str = "select session_id s, seq n, type r, time_created t, case type when 'user' then json_extract(data,'$.text') else \
 (select group_concat(json_extract(j.value,'$.text'), char(10)) from json_each(data,'$.content') j where json_extract(j.value,'$.type')='text') end x \
 from session_message where type in ('user','assistant') order by session_id, seq";
const OPENCODE_OLD: &str = "select p.session_id s, row_number() over (partition by p.session_id order by p.time_created, p.id) n, json_extract(m.data,'$.role') r, \
 p.time_created t, json_extract(p.data,'$.text') x from part p join message m on m.id = p.message_id where json_extract(p.data,'$.type')='text' order by p.session_id, n";

fn opencode_db() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| Some(dirs_next::home_dir()?.join(".local/share")))?;
    Some(data.join("opencode/opencode.db")).filter(|p| p.is_file())
}

fn rows(db: &Path, sql: &str) -> Vec<Value> {
    let mut c = std::process::Command::new("/usr/bin/sqlite3");
    c.args(["-readonly", "-init", "/dev/null", "-cmd", ".timeout 1000", "-json"]).arg(db).arg(sql);
    let out = crate::opencode::output_capped(&mut c, Duration::from_secs(10)).ok().filter(|o| o.status.success());
    out.and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or_default()
}

fn load(db: &Path) -> Database {
    let mut all = Database::default();
    for (sql, table) in [(OPENCODE_NEW, "session_v2"), (OPENCODE_OLD, "session")] {
        let mut found: HashMap<String, Vec<Stored>> = HashMap::new();
        for r in rows(db, sql) {
            let (Some(s), Some(number), Some(text)) = (r["s"].as_str(), r["n"].as_u64(), r["x"].as_str()) else { continue };
            let role = if r["r"] == "user" { Role::User } else { Role::Assistant };
            if !text.trim().is_empty() {
                found.entry(s.into()).or_default().push(Stored { number, message: Message { role, at: r["t"].as_i64(), text: text.into() } });
            }
        }
        for (s, m) in found {
            all.talks.entry(s).or_insert(m);
        }
        for r in rows(db, &format!("select id, directory d, title t, parent_id p, time_updated u from {table}")) {
            let Some(id) = r["id"].as_str() else { continue };
            let text = |k: &str| r[k].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
            all.origins.entry(id.into()).or_insert(Origin { cwd: text("d").unwrap_or_default(), name: text("t"), changed: r["u"].as_i64(), helper: r["p"].is_string() });
        }
    }
    all
}

type Stamp = Vec<Option<(u64, i64)>>;

fn stamp(p: &Path) -> Option<(u64, i64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.len(), m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64))
}

fn opencode(db: Option<PathBuf>) -> Arc<Database> {
    static LAST: Mutex<Option<(PathBuf, Stamp, Arc<Database>)>> = Mutex::new(None);
    let Some(db) = db else { return Arc::default() };
    let now: Stamp = ["", "-wal"].iter().map(|s| stamp(Path::new(&format!("{}{s}", db.display())))).collect();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, d)) = last.as_ref().filter(|(p, s, _)| *p == db && *s == now) {
        return d.clone();
    }
    let d = Arc::new(load(&db));
    *last = Some((db, now, d.clone()));
    d
}

// ── One conversation ─────────────────────────────────────────────────────────

/// Places in a text to mark: start and length, counted as `NSString` does.
type Marks = Vec<[u32; 2]>;

#[derive(Debug, Clone, Serialize)]
pub struct Passage {
    pub message: u64,
    pub role: Role,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    pub snippet: String,
    pub marks: Marks,
    #[serde(skip)]
    rank: (u32, bool, bool, usize, u64),
    #[serde(skip)]
    has: u32,
}

#[derive(Debug, Clone, Default)]
struct Found {
    has: u32,
    hits: Hits,
    passages: Vec<Passage>,
}

impl Found {
    fn look(&mut self, q: &Query, number: u64, m: &Message) {
        let text = one_line(&m.text);
        let (mut low, mut at) = (Vec::with_capacity(text.len()), Vec::with_capacity(text.len()));
        fold(text.as_bytes(), &mut low, Some(&mut at));
        let has = q.in_text(&low);
        if has == 0 {
            return;
        }
        let hits: usize = q.terms.iter().map(|f| f.find_iter(&low).count()).sum();
        self.has |= has;
        self.hits.add(has.count_ones(), number);
        let whole = q.whole.as_ref().and_then(|f| f.find(&low));
        let rank = (has.count_ones(), m.role != Role::Tool, whole.is_some(), hits.min(3), number);
        // The best few of each set of words: which sets matter is known only at the end.
        let same: Vec<usize> = (0..self.passages.len()).filter(|i| self.passages[*i].has == has).collect();
        let worst = same.iter().copied().min_by_key(|i| self.passages[*i].rank);
        if same.len() >= PASSAGES && worst.is_some_and(|w| self.passages[w].rank >= rank) {
            return;
        }
        let snippet = snippet(&text, &low, &at, q, whole);
        let p = Passage { message: number, role: m.role, at: m.at, marks: marks(&snippet, q), snippet, rank, has };
        match worst {
            Some(w) if same.len() >= PASSAGES => self.passages[w] = p,
            _ => self.passages.push(p),
        }
    }

    /// The best passage, then those that show words it lacks, then the next best.
    fn best(&mut self) {
        self.passages.sort_by(|a, b| b.rank.cmp(&a.rank));
        let mut out: Vec<Passage> = Vec::new();
        for new_words in [true, false] {
            for p in &self.passages {
                let shown = out.iter().fold(0, |m, o| m | o.has);
                if out.len() < PASSAGES && (!new_words || p.has & !shown != 0) && !out.iter().any(|o| o.message == p.message && o.role == p.role) {
                    out.push(p.clone());
                }
            }
        }
        self.passages = out;
    }
}

/// The text around the place where most of the words are near each other.
fn snippet(text: &str, low: &[u8], at: &[u32], q: &Query, whole: Option<usize>) -> String {
    let start = whole.unwrap_or_else(|| {
        let mut places: Vec<(usize, usize)> = q.terms.iter().enumerate().flat_map(|(i, f)| f.find_iter(low).take(50).map(move |p| (p, i))).collect();
        places.sort_unstable();
        let near = |i: usize| places[i..].iter().take_while(|(p, _)| *p < places[i].0 + 2 * AROUND_HIT).fold(0u32, |m, (_, t)| m | 1 << t).count_ones();
        (0..places.len()).max_by_key(|i| (near(*i), std::cmp::Reverse(*i))).map_or(0, |i| places[i].0)
    });
    let hit = at.get(start).copied().unwrap_or(0) as usize;
    let from = text[..hit].char_indices().rev().take(AROUND_HIT / 2).last().map_or(hit, |(i, _)| i);
    let to = text[hit..].char_indices().nth(2 * AROUND_HIT).map_or(text.len(), |(i, _)| hit + i);
    // Whole words, unless one is very long.
    let from = if from == 0 { 0 } else { text[from..hit].find(' ').map_or(from, |i| from + i + 1) };
    let to = if to == text.len() { to } else { text[hit..to].rfind(' ').filter(|i| *i > AROUND_HIT / 2).map_or(to, |i| hit + i) };
    format!("{}{}{}", if from > 0 { "…" } else { "" }, &text[from..to], if to < text.len() { "…" } else { "" })
}

fn marks(text: &str, q: &Query) -> Marks {
    let (mut low, mut at) = (Vec::with_capacity(text.len()), Vec::with_capacity(text.len()));
    fold(text.as_bytes(), &mut low, Some(&mut at));
    // A phrase goes on after a line break.
    let mut space = false;
    let keep: Vec<bool> = low.iter().map(|b| { let was = std::mem::replace(&mut space, b.is_ascii_whitespace()); !(was && space) }).collect();
    let low: Vec<u8> = low.iter().zip(&keep).filter(|(_, k)| **k).map(|(b, _)| if b.is_ascii_whitespace() { b' ' } else { *b }).collect();
    let mut i = 0;
    at.retain(|_| { i += 1; keep[i - 1] });
    let end = |i: usize| at.get(i).map_or(text.len(), |p| *p as usize);
    let mut found: Vec<(usize, usize)> = q.terms.iter().zip(&q.lens).flat_map(|(f, n)| f.find_iter(&low).take(500).map(|p| (end(p), end(p + *n))).collect::<Vec<_>>()).collect();
    found.sort_unstable();
    let (mut out, mut byte, mut unit): (Marks, usize, u32) = (vec![], 0, 0);
    for (from, to) in found {
        if to <= byte {
            continue;
        }
        let len = text[from.max(byte)..to].encode_utf16().count() as u32;
        match out.last_mut().filter(|_| from < byte) {
            Some(last) => last[1] += len,
            None => {
                unit += text[byte..from].encode_utf16().count() as u32;
                out.push([unit, len]);
            }
        }
        (byte, unit) = (to, unit + len);
    }
    out
}

/// Calls `f` with the number (from 1), the place and the bytes of each line, until it says false.
fn lines(path: &Path, mut f: impl FnMut(u64, u64, &[u8]) -> bool) -> std::io::Result<()> {
    let mut r = BufReader::with_capacity(1 << 20, std::fs::File::open(path)?);
    let (mut line, mut number, mut place) = (Vec::new(), 0, 0u64);
    loop {
        line.clear();
        let n = r.read_until(b'\n', &mut line)?;
        number += 1;
        if n == 0 || !f(number, place, &line) {
            return Ok(());
        }
        place += n as u64;
    }
}

/// `None`: stopped, so nothing is known about the file.
fn look_in_file(path: &Path, agent: Agent, q: &Query, stop: &dyn Fn() -> bool) -> Option<Found> {
    let mut found = Found::default();
    if std::fs::metadata(path).map_or(true, |m| m.len() > FILE_CAP) {
        return Some(found);
    }
    let (mut low, mut stopped) = (Vec::new(), false);
    let _ = lines(path, |number, _, line| {
        stopped = stop();
        low.clear();
        fold(line, &mut low, None);
        // Most lines have none of the words and are never parsed.
        if !stopped && q.raw.iter().any(|f| f.find(&low).is_some()) {
            for m in agent.messages(line) {
                found.look(q, number, &m);
            }
        }
        !stopped
    });
    found.best();
    (!stopped).then_some(found)
}

fn look_cached(path: &Path, agent: Agent, q: &Query, stop: &dyn Fn() -> bool) -> Option<Found> {
    type Cache = HashMap<(PathBuf, String), ((u64, i64), Found)>;
    static KNOWN: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);
    let now = stamp(path)?;
    let key = (path.to_path_buf(), q.key.clone());
    if let Some((at, f)) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        if *at == now {
            return Some(f.clone());
        }
    }
    let f = look_in_file(path, agent, q, stop)?;
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if known.len() >= CACHED {
        known.clear();
    }
    known.insert(key, (now, f.clone()));
    Some(f)
}

// ── The search ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Match {
    pub session_id: String,
    pub agent: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The best passage's, for a list that shows one.
    pub snippet: String,
    /// Messages with a hit.
    pub match_count: u32,
    pub score: f64,
    /// When the conversation last changed, in ms.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed: Option<i64>,
    #[serde(skip)]
    pub cwd: String,
    #[serde(skip)]
    pub name: Option<String>,
    /// For a conversation that was not in `sessions`: Codex and OpenCode list only their latest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<crate::history::SessionHistoryEntry>,
    pub passages: Vec<Passage>,
}

/// Where the histories are, and which files may be opened.
struct Places {
    claude: Box<dyn Fn(&SessionRef) -> Option<PathBuf> + Sync>,
    codex: Option<PathBuf>,
    opencode: Option<PathBuf>,
}

impl Places {
    fn of_user() -> Self {
        Self { claude: Box::new(crate::sessions::resolve_transcript), codex: crate::codex::sessions_root(), opencode: opencode_db() }
    }
}

/// Every conversation file of Codex by its id.
fn codex_files(root: Option<&Path>) -> HashMap<String, PathBuf> {
    fn walk(dir: &Path, depth: u8, out: &mut HashMap<String, PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let (p, Ok(kind)) = (e.path(), e.file_type()) else { continue };
            if kind.is_dir() && depth > 0 {
                walk(&p, depth - 1, out);
            } else if kind.is_file() {
                let id = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".jsonl")).and_then(|n| n.get(n.len().checked_sub(36)?..));
                if let Some(id) = id.filter(|i| crate::codex::is_thread_id(i)) {
                    out.insert(id.into(), p.clone());
                }
            }
        }
    }
    let mut out = HashMap::new();
    if let Some(r) = root {
        walk(r, 3, &mut out);
    }
    out
}

/// Where a Codex conversation is from, by the first line of its file, which never changes.
fn codex_origin(path: &Path) -> Origin {
    static KNOWN: LazyLock<Mutex<HashMap<PathBuf, Origin>>> = LazyLock::new(Default::default);
    if let Some(o) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get(path) {
        return o.clone();
    }
    let mut line = Vec::new();
    let read = std::fs::File::open(path).and_then(|f| BufReader::new(f.take(4 << 20)).read_until(b'\n', &mut line));
    let Ok(v) = serde_json::from_slice::<Value>(&line) else { return Origin::default() };
    let o = Origin { cwd: v["payload"]["cwd"].as_str().unwrap_or_default().into(), helper: !v["payload"]["parent_thread_id"].is_null(), ..Default::default() };
    if read.is_ok() {
        KNOWN.lock().unwrap_or_else(|e| e.into_inner()).insert(path.into(), o.clone());
    }
    o
}

/// The conversations with all words of `query`, best first: those in `sessions`, and with `all` every other one on this Mac. The names
/// and folders in `sessions` count as text. What was found so far when `stop` says so.
fn search(query: &str, sessions: &[SessionRef], all: bool, stop: &(dyn Fn() -> bool + Sync)) -> Vec<Match> {
    search_in(&Places::of_user(), query, sessions, if all { crate::sessions::all_transcript_refs() } else { vec![] }, all, stop)
}

/// The search of the Sessions page, which asks again with each key: a newer one ends this one.
pub fn search_page(query: &str, sessions: &[SessionRef], all: bool, cancel: &std::sync::atomic::AtomicBool) -> Vec<Match> {
    static NEWEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let me = NEWEST.fetch_add(1, Ordering::SeqCst) + 1;
    search(query, sessions, all, &|| cancel.load(Ordering::Relaxed) || NEWEST.load(Ordering::SeqCst) != me)
}

// ── The tools of agents ──────────────────────────────────────────────────────

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    query: String,
    agent: Option<String>,
    folder: Option<String>,
    days: Option<u32>,
    limit: Option<usize>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Reading {
    session: String,
    message: Option<u64>,
    limit: Option<usize>,
}

fn day_and_time(ms: Option<i64>) -> Value {
    ms.and_then(chrono::DateTime::from_timestamp_millis).map_or(Value::Null, |t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string().into())
}

/// `search_history`. `own`: the conversation of the caller, which has the words because it just asked for them.
pub fn tool_search(args: Value, own: &str) -> Result<Value, String> {
    let a: Asked = serde_json::from_value(args).map_err(|e| e.to_string())?;
    if terms(&a.query).is_empty() {
        return Err("`query` needs a word of at least two letters.".into());
    }
    let agents = match a.agent.as_deref() {
        None => vec!["claude".to_owned(), "codex".into(), "opencode".into()],
        Some(x) => vec![Agent::of(Some(x)).ok_or("`agent` is claude, codex or opencode.")?.name().to_owned()],
    };
    let known = crate::history::list_session_history_for(&agents)?;
    let folder = a.folder.as_deref().map(|f| folded(f.trim_end_matches('/')));
    let refs: Vec<SessionRef> = known.iter()
        .map(|e| SessionRef { id: e.session_id.clone(), cwd: e.cwd.clone(), path: Some(e.path.clone()).filter(|p| !p.is_empty()), agent: Some(e.agent.clone()), name: e.name.clone() })
        .collect();
    let since = a.days.map(|d| chrono::Utc::now().timestamp_millis() - i64::from(d) * 86_400_000);
    let mut found = search(&a.query, &refs, true, &|| false);
    found.retain(|m| m.session_id != own && folder.as_ref().is_none_or(|f| Finder::new(f).find(&folded(&m.cwd)).is_some()) && agents.iter().any(|x| x == m.agent) && since.is_none_or(|s| m.changed.is_some_and(|c| c >= s)));
    let limit = a.limit.unwrap_or(10).clamp(1, 50);
    let sessions: Vec<Value> = found.iter().take(limit).map(|m| {
        serde_json::json!({
            "session": m.session_id, "agent": m.agent, "name": m.name, "folder": m.cwd, "last": day_and_time(m.changed), "hits": m.match_count,
            "passages": m.passages.iter().map(|p| serde_json::json!({ "message": p.message, "who": p.role, "when": day_and_time(p.at), "text": p.snippet })).collect::<Vec<_>>(),
        })
    }).collect();
    Ok(serde_json::json!({ "sessions": sessions, "more": found.len().saturating_sub(limit) }))
}

/// `read_history`
pub fn tool_read(args: Value) -> Result<Value, String> {
    let a: Reading = serde_json::from_value(args).map_err(|e| e.to_string())?;
    if !crate::history::safe_session_id(&a.session) {
        return Err("`session` is the id from search_history.".into());
    }
    let of = |agent: Agent| around(&SessionRef { id: a.session.clone(), agent: Some(agent.name().into()), ..Default::default() }, a.message, a.limit.unwrap_or(20).min(100), None);
    let (agent, r) = [Agent::Claude, Agent::Codex, Agent::Opencode].into_iter().find_map(|g| of(g).ok().map(|r| (g, r))).ok_or("There is no stored conversation with this id.")?;
    let messages: Vec<Value> = r.messages.iter().map(|t| serde_json::json!({ "message": t.message, "who": t.role, "when": day_and_time(t.at), "text": t.text })).collect();
    Ok(serde_json::json!({ "session": a.session, "agent": agent.name(), "messages": messages, "earlier": r.earlier, "later": r.later }))
}

fn search_in(places: &Places, query: &str, sessions: &[SessionRef], claude: Vec<SessionRef>, all: bool, stop: &(dyn Fn() -> bool + Sync)) -> Vec<Match> {
    let Some(q) = Query::new(query) else { return vec![] };
    let codex = codex_files(places.codex.as_deref());
    let opencode = opencode(places.opencode.clone());
    let mut refs: Vec<SessionRef> = sessions.to_vec();
    let listed = refs.len();
    if all {
        let named: std::collections::HashSet<String> = refs.iter().map(|r| r.id.clone()).collect();
        let other = |id: &String, a: Agent, o: Origin| (!o.helper).then(|| SessionRef { id: id.clone(), cwd: o.cwd, agent: Some(a.name().into()), name: o.name, path: None });
        let more = claude.into_iter()
            .chain(codex.iter().filter(|(i, _)| !named.contains(*i)).filter_map(|(i, p)| other(i, Agent::Codex, codex_origin(p))))
            .chain(opencode.talks.keys().filter_map(|i| other(i, Agent::Opencode, opencode.origins.get(i).cloned().unwrap_or_default())));
        refs.extend(more.filter(|r| !named.contains(&r.id)));
    }
    let one = |r: &SessionRef, listed: bool| -> Option<Match> {
        let agent = Agent::of(r.agent.as_deref())?;
        let (path, found) = match agent {
            Agent::Opencode => {
                let mut f = Found::default();
                opencode.talks.get(&r.id).into_iter().flatten().for_each(|m| f.look(&q, m.number, &m.message));
                f.best();
                (None, f)
            }
            Agent::Codex => (codex.get(&r.id).cloned(), Found::default()),
            Agent::Claude => ((places.claude)(r), Found::default()),
        };
        let found = match &path { Some(p) => look_cached(p, agent, &q, stop)?, None => found };
        let changed = path.as_deref().and_then(stamp).map(|s| s.1).or_else(|| opencode.origins.get(&r.id)?.changed).or_else(|| opencode.talks.get(&r.id)?.last()?.message.at);
        let mut m = score(&q, r, agent, path, found, changed)?;
        m.entry = (!listed && agent != Agent::Claude).then(|| crate::history::unlisted_entry(agent.name(), r, changed.unwrap_or(0)));
        Some(m)
    };
    let next = AtomicUsize::new(0);
    let out = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 8).min(refs.len().max(1));
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| while !stop() {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(r) = refs.get(i) else { break };
                if let Some(m) = one(r, i < listed) {
                    out.lock().unwrap_or_else(|e| e.into_inner()).push(m);
                }
            });
        }
    });
    let mut out = out.into_inner().unwrap_or_else(|e| e.into_inner());
    out.sort_by(|a: &Match, b: &Match| b.score.total_cmp(&a.score).then_with(|| a.session_id.cmp(&b.session_id)));
    out.truncate(MAX_SESSIONS);
    out
}

fn score(q: &Query, r: &SessionRef, agent: Agent, path: Option<PathBuf>, f: Found, changed: Option<i64>) -> Option<Match> {
    let name = q.in_text(&folded(&one_line(r.name.as_deref().unwrap_or_default())));
    let place = q.in_text(&folded(&r.cwd));
    if f.has | name | place != q.all() {
        return None;
    }
    let mut score = match f.passages.first() {
        // Words that the name or the folder has are not missing in the message.
        Some(p) if p.has | name | place == q.all() => if p.role == Role::Tool { 40.0 } else { 100.0 },
        Some(p) => if p.role == Role::Tool { 10.0 } else { 60.0 },
        None => 0.0,
    };
    score += if f.passages.iter().any(|p| p.rank.2 && p.role != Role::Tool) { 30.0 } else { 0.0 };
    score += 50.0 * f64::from(name.count_ones()) / f64::from(q.all().count_ones());
    score += (4.0 * ((1 + f.hits.messages.len()) as f64).log2()).min(20.0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let days = changed.map_or(3650.0, |c| (now - c).max(0) as f64 / 86_400_000.0);
    score += 20.0 * 0.5f64.powf(days / 30.0);
    Some(Match {
        session_id: r.id.clone(),
        agent: agent.name(),
        path: path.map(|p| p.to_string_lossy().into_owned()),
        snippet: f.passages.first().map(|p| p.snippet.clone()).unwrap_or_default(),
        match_count: f.hits.messages.len() as u32,
        score: (score * 10.0).round() / 10.0,
        changed,
        passages: f.passages,
        cwd: r.cwd.clone(),
        name: r.name.clone(),
        entry: None,
    })
}

// ── Reading around a passage ─────────────────────────────────────────────────

#[derive(Debug, Serialize)]
pub struct Turn {
    pub message: u64,
    pub role: Role,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub marks: Marks,
}

#[derive(Debug, Serialize, Default)]
pub struct Around {
    pub messages: Vec<Turn>,
    /// There is more of the conversation before and after.
    pub earlier: bool,
    pub later: bool,
    /// With a query: every message that has as many of its words as any other, first to last.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hits: Vec<u64>,
}

/// Longest text of a message; the one that was asked for may be longer.
const TURN: usize = 4_000;
const ASKED: usize = 60_000;

fn turn(number: u64, m: Message, asked: bool) -> Turn {
    let max = if asked { ASKED } else { TURN };
    let mut text = m.text.trim().to_owned();
    if let Some((cut, _)) = text.char_indices().nth(max) {
        text.truncate(cut);
        text.push_str("\n… [cut]");
    }
    Turn { message: number, role: m.role, at: m.at, text, marks: vec![] }
}

/// The messages that have as many of the words as any other.
#[derive(Debug, Clone, Default)]
struct Hits {
    words: u32,
    messages: Vec<u64>,
}

impl Hits {
    fn look(&mut self, q: &Query, number: u64, m: &Message) {
        self.add(q.in_text(&folded(&one_line(&m.text))).count_ones(), number);
    }

    fn add(&mut self, words: u32, number: u64) {
        if words > self.words {
            (self.words, self.messages) = (words, vec![]);
        }
        if words > 0 && words == self.words && self.messages.last() != Some(&number) {
            self.messages.push(number);
        }
    }
}

/// What was said around `message`, or at the end. Tool output only if it is the message itself.
/// With a query its words are marked and the messages with a hit are listed.
pub fn around(r: &SessionRef, message: Option<u64>, limit: usize, query: Option<&str>) -> Result<Around, String> {
    let places = Places::of_user();
    let mut out = around_in(&places, r, message, limit.clamp(1, 400))?;
    if let Some(q) = query.and_then(Query::new) {
        for t in &mut out.messages {
            t.marks = marks(&t.text, &q);
        }
        out.hits = hits_in(&places, r, &q);
    }
    Ok(out)
}

fn hits_in(places: &Places, r: &SessionRef, q: &Query) -> Vec<u64> {
    let mut hits = Hits::default();
    match Agent::of(r.agent.as_deref()) {
        Some(Agent::Opencode) => opencode(places.opencode.clone()).talks.get(&r.id).into_iter().flatten().for_each(|m| hits.look(q, m.number, &m.message)),
        Some(agent) => if let Some(path) = file_of(places, agent, r) {
            let mut low = Vec::new();
            let _ = lines(&path, |number, _, line| {
                low.clear();
                fold(line, &mut low, None);
                if q.raw.iter().any(|f| f.find(&low).is_some()) {
                    agent.messages(line).iter().for_each(|m| hits.look(q, number, m));
                }
                true
            });
        },
        None => {}
    }
    hits.messages
}

fn file_of(places: &Places, agent: Agent, r: &SessionRef) -> Option<PathBuf> {
    if agent == Agent::Codex { codex_files(places.codex.as_deref()).remove(&r.id) } else { (places.claude)(r) }
}

fn around_in(places: &Places, r: &SessionRef, message: Option<u64>, limit: usize) -> Result<Around, String> {
    const NONE: &str = "There is no stored conversation with this id.";
    let agent = Agent::of(r.agent.as_deref()).ok_or("Unknown agent.")?;
    let before = message.map_or(limit, |_| limit / 2);
    let wanted = |n: u64, m: &Message| m.role != Role::Tool || Some(n) == message;
    let mut out = Around::default();
    if agent == Agent::Opencode {
        let db = opencode(places.opencode.clone());
        let all = db.talks.get(&r.id).ok_or(NONE)?;
        let at = message.map_or(all.len(), |n| all.partition_point(|m| m.number < n));
        let (from, to) = (at.saturating_sub(before), (at + limit - before.min(limit)).min(all.len()));
        out.messages = all[from..to].iter().map(|m| turn(m.number, Message { role: m.message.role, at: m.message.at, text: m.message.text.clone() }, Some(m.number) == message)).collect();
        (out.earlier, out.later) = (from > 0, to < all.len());
        return Ok(out);
    }
    let path = file_of(places, agent, r).ok_or(NONE)?;
    // Only the places of the earlier lines are kept: one line can be many megabytes.
    let mut earlier: Vec<(u64, u64, usize)> = Vec::new();
    let mut later = Vec::new();
    lines(&path, |number, place, line| {
        if message.is_none_or(|m| number < m) {
            earlier.push((number, place, line.len()));
            return true;
        }
        for m in agent.messages(line).into_iter().filter(|m| wanted(number, m)) {
            if later.len() == limit - before.min(limit) {
                out.later = true;
                return false;
            }
            later.push(turn(number, m, Some(number) == message));
        }
        true
    }).map_err(|e| format!("The conversation could not be read: {e}"))?;
    let mut f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
    let mut first: Vec<Turn> = Vec::new();
    for (number, place, len) in earlier.into_iter().rev() {
        let mut line = vec![0; len];
        if f.seek(SeekFrom::Start(place)).and_then(|_| f.read_exact(&mut line)).is_err() {
            break;
        }
        for m in agent.messages(&line).into_iter().rev().filter(|m| wanted(number, m)) {
            if first.len() == before {
                out.earlier = true;
                break;
            }
            first.push(turn(number, m, false));
        }
        if out.earlier {
            break;
        }
    }
    first.reverse();
    first.append(&mut later);
    out.messages = first;
    Ok(out)
}

#[cfg(test)]
#[path = "history_search_tests.rs"]
mod tests;

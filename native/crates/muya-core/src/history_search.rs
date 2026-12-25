//! Search in the conversations of Claude Code, Codex and OpenCode (docs/prd-history-search.md). The files are read each time and
//! never changed; what a file answered is kept in memory until it changes. Nothing is stored on disk.
use crate::sessions::SessionRef;
use memchr::memmem::Finder;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

mod mask;
mod opencode;
pub use mask::Mask;
use mask::Store;
use opencode::Problem;

const FILE_CAP: u64 = 512 * 1024 * 1024;
/// Longest line that is read. The three programs send no request that is larger, so no message is.
const LINE_CAP: usize = 32 * 1024 * 1024;
const MAX_SESSIONS: usize = 200;
const PASSAGES: usize = 3;
/// So many of the unreadable are named.
const UNREADABLE: usize = 10;
const AROUND_HIT: usize = 70;
const MAX_TERMS: usize = 24;
/// Bytes kept of what files answered.
const CACHED: usize = 32 * 1024 * 1024;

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
    /// The person who sat there.
    User,
    Assistant,
    Tool,
    /// Came in like something the person typed, but from another session, a paired Mac or a program.
    Session,
}

impl Role {
    /// Who wrote a text that stands in the place of the person's. One that only quotes such a message counts as one too: the other
    /// mistake would lend it the person's word.
    fn of_user(text: &str) -> Self {
        const MARKS: [&str; 7] = ["<channel ", "[Muya] ", "<teammate-message", "<cross-session-message", "<task-notification>", "<bash-stdout>", "<local-command-stdout>"];
        let typed = text.split("[message from ").skip(1).any(|t| t.lines().next().is_some_and(|l| l.contains(" via Muya]")));
        if typed || MARKS.iter().any(|m| text.contains(m)) { Self::Session } else { Self::User }
    }
}

#[derive(Clone)]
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
    // The task of a helper is written by the conversation that started it.
    let role = if v["isSidechain"] == true && role == Role::User { Role::Session } else { role };
    both(role, said, tool, time_of(v))
}

fn both(role: Role, said: String, tool: String, at: Option<i64>) -> Vec<Message> {
    let role = if role == Role::User { Role::of_user(&said) } else { role };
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

#[derive(Debug, Clone, Default)]
struct Origin {
    cwd: String,
    name: Option<String>,
    changed: Option<i64>,
    /// Started by another conversation, whose results are what counts.
    helper: bool,
}

fn stamp(p: &Path) -> Option<(u64, i64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.len(), m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64))
}

// ── Who asks ─────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Tools {
    All,
    /// Only the message that was asked for.
    Asked,
    None,
}

/// What the one who asks gets to see.
struct View<'a> {
    /// `None`: the operator.
    mask: Option<&'a Mask>,
    tools: Tools,
}

const OPERATOR: View = View { mask: None, tools: Tools::All };

impl View<'_> {
    fn text(&self, s: String) -> String {
        match self.mask { Some(m) => m.hide(s), None => s }
    }

    /// Belongs in the key of what is kept: nobody gets an answer that was made for another view.
    fn key(&self) -> (u64, Tools) {
        (self.mask.map_or(0, |m| m.generation), self.tools)
    }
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
    /// A line was too long, so not all of the file was looked at.
    partly: bool,
}

impl Found {
    fn look(&mut self, q: &Query, number: u64, m: &Message, view: &View) {
        if m.role == Role::Tool && view.tools == Tools::None {
            return;
        }
        let text = match view.mask {
            // Masking takes longer than looking, and most messages have none of the words.
            Some(_) if q.in_text(&folded(&one_line(&m.text))) == 0 => return,
            // First masked, then everything else: words, numbers of hits and places to cut say nothing about a value.
            Some(mask) => one_line(&mask.hide(m.text.clone())),
            None => one_line(&m.text),
        };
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

/// Calls `f` with the number (from 1), the place and the bytes of each line, until it says false. A line longer than `LINE_CAP` is left out,
/// and the answer is then true.
fn lines(path: &Path, mut f: impl FnMut(u64, u64, &[u8]) -> bool) -> std::io::Result<bool> {
    let mut r = BufReader::with_capacity(1 << 20, std::fs::File::open(path)?);
    let (mut line, mut number, mut place, mut skipped) = (Vec::new(), 0, 0u64, false);
    loop {
        line.clear();
        let mut n = r.by_ref().take(LINE_CAP as u64 + 1).read_until(b'\n', &mut line)? as u64;
        number += 1;
        if n > LINE_CAP as u64 {
            skipped = true;
            if line.last() != Some(&b'\n') {
                n += r.skip_until(b'\n')? as u64;
            }
        } else if n == 0 || !f(number, place, &line) {
            return Ok(skipped);
        }
        place += n;
    }
}

enum Missed {
    Stopped,
    /// Why nothing, or not all, of it is known.
    Unreadable(String),
}

fn look_in_file(path: &Path, agent: Agent, q: &Query, view: &View, stop: &dyn Fn() -> bool) -> Result<Found, Missed> {
    let mut found = Found::default();
    if std::fs::metadata(path).is_ok_and(|m| m.len() > FILE_CAP) {
        return Err(Missed::Unreadable(format!("larger than {} MB", FILE_CAP >> 20)));
    }
    let (mut low, mut stopped) = (Vec::new(), false);
    let read = lines(path, |number, _, line| {
        stopped = stop();
        low.clear();
        fold(line, &mut low, None);
        // Most lines have none of the words and are never parsed.
        if !stopped && q.raw.iter().any(|f| f.find(&low).is_some()) {
            for m in agent.messages(line) {
                found.look(q, number, &m, view);
            }
        }
        !stopped
    });
    match read {
        _ if stopped => Err(Missed::Stopped),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Missed::Unreadable(e.to_string())),
        r => {
            found.best();
            found.partly = r.unwrap_or(false);
            Ok(found)
        }
    }
}

type Asked = (PathBuf, String, (u64, Tools));

/// What files answered, until they change. Only whole answers are kept.
#[derive(Default)]
struct Known {
    of: HashMap<Asked, ((u64, i64), Found)>,
    bytes: usize,
}

impl Known {
    fn keep(&mut self, key: Asked, at: (u64, i64), f: &Found, most: usize) {
        let size = |k: &Asked, f: &Found| {
            let passages: usize = f.passages.iter().map(|p| std::mem::size_of::<Passage>() + p.snippet.len() + p.marks.len() * 8).sum();
            std::mem::size_of::<(Asked, Found)>() + k.0.as_os_str().len() + k.1.len() + f.hits.messages.len() * 8 + passages
        };
        let new = size(&key, f);
        if self.bytes + new > most {
            (self.of, self.bytes) = Default::default();
        }
        if new > most {
            return;
        }
        if let Some((_, old)) = self.of.remove(&key) {
            self.bytes -= size(&key, &old);
        }
        self.bytes += new;
        self.of.insert(key, (at, f.clone()));
    }
}

fn look_cached(path: &Path, agent: Agent, q: &Query, view: &View, stop: &dyn Fn() -> bool) -> Result<Found, Missed> {
    static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Default::default);
    // It is gone since it was listed.
    let Some(now) = stamp(path) else { return Ok(Found::default()) };
    let key = (path.to_path_buf(), q.key.clone(), view.key());
    if let Some((at, f)) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).of.get(&key) {
        if *at == now {
            return Ok(f.clone());
        }
    }
    let f = look_in_file(path, agent, q, view, stop)?;
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).keep(key, now, &f, CACHED);
    Ok(f)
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
    /// Every conversation of Claude.
    listed: Box<dyn Fn() -> Vec<SessionRef> + Sync>,
    claude: Box<dyn Fn(&SessionRef) -> Option<PathBuf> + Sync>,
    codex: Option<PathBuf>,
    opencode: Option<PathBuf>,
}

impl Places {
    fn of_user() -> Self {
        Self { listed: Box::new(crate::sessions::all_transcript_refs), claude: Box::new(crate::sessions::resolve_transcript), codex: crate::codex::sessions_root(), opencode: opencode::path() }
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

/// Which conversations count. All of this is decided before anything is read or cut.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct Filter {
    /// "claude", "codex" or "opencode"; all three when absent.
    pub agent: Option<String>,
    /// In the path of the folder.
    pub folder: Option<String>,
    /// In the name, where one is known.
    pub name: Option<String>,
    /// How the id begins.
    pub id: Option<String>,
    /// Changed since then, in ms.
    pub since: Option<i64>,
    /// Ids that `folder`, `name` and `since` do not leave out: the page knows more about those that run.
    pub keep: Vec<String>,
    /// Only in one of these folders or below it.
    #[serde(skip)]
    within: Option<Vec<String>>,
    /// Never these ids.
    #[serde(skip)]
    without: Vec<String>,
}

impl Filter {
    fn wants(&self, a: Agent) -> bool {
        self.agent.as_deref().is_none_or(|x| x == a.name())
    }
}

fn has(text: &str, part: &str) -> bool {
    Finder::new(&folded(part)).find(&folded(text)).is_some()
}

/// `folders` names the same place in several ways. An unknown folder is below none.
fn below(cwd: &str, folders: &[String]) -> bool {
    folders.iter().any(|f| cwd.strip_prefix(f.as_str()).is_some_and(|rest| rest.is_empty() || (rest.starts_with('/') && !holds_home(f))))
}

/// The home folder and those above it hold everybody's work: being in one of them is no reason to see what is below.
fn holds_home(f: &str) -> bool {
    dirs_next::home_dir().is_some_and(|h| h.starts_with(f) || h.canonicalize().is_ok_and(|h| h.starts_with(f)))
}

struct Search<'a> {
    query: &'a str,
    /// Their names and folders count as text.
    sessions: &'a [SessionRef],
    /// And every other conversation on this Mac.
    all: bool,
    filter: &'a Filter,
    view: &'a View<'a>,
    threads: usize,
    /// How long OpenCode's database is waited for.
    patience: Duration,
    stop: &'a (dyn Fn() -> bool + Sync),
}

#[derive(Debug, Default, Serialize)]
pub struct Outcome {
    /// Best first, at most `MAX_SESSIONS`.
    pub matches: Vec<Match>,
    /// How many there are, also those that were cut.
    pub total: usize,
    /// Everything that counts was looked at.
    pub complete: bool,
    /// What could not be read, and why.
    pub unreadable: Vec<String>,
    /// OpenCode's conversations as they are now are not among the results: they were still being read.
    pub late: bool,
}

/// The search of the Sessions page, which asks again with each key: a newer one ends this one.
pub fn search_page(query: &str, sessions: &[SessionRef], all: bool, filter: &Filter, cancel: &AtomicBool) -> Outcome {
    static NEWEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let me = NEWEST.fetch_add(1, Ordering::SeqCst) + 1;
    let stop = || cancel.load(Ordering::Relaxed) || NEWEST.load(Ordering::SeqCst) != me;
    search_in(&Places::of_user(), &Search { query, sessions, all, filter, view: &OPERATOR, threads: 8, patience: PATIENCE, stop: &stop })
}

/// Calls `f` for each item on several threads, first to last. The second is false when `stop` came before the end.
fn spread<T: Sync, R: Send>(items: &[T], threads: usize, stop: &(dyn Fn() -> bool + Sync), f: impl Fn(&T) -> Option<R> + Sync) -> (Vec<R>, bool) {
    let (next, out) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, threads).min(items.len().max(1));
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| while !stop() {
                let Some(i) = items.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                if let Some(r) = f(i) {
                    out.lock().unwrap_or_else(|e| e.into_inner()).push(r);
                }
            });
        }
    });
    let all = next.into_inner() >= items.len();
    (out.into_inner().unwrap_or_else(|e| e.into_inner()), all)
}

/// A conversation that counts, and where it is.
struct Place {
    r: SessionRef,
    listed: bool,
    agent: Agent,
    path: Option<PathBuf>,
    changed: Option<i64>,
}

fn search_in(places: &Places, s: &Search) -> Outcome {
    let Some(q) = Query::new(s.query) else { return Outcome { complete: true, ..Default::default() } };
    let (filter, view) = (s.filter, s.view);
    let codex = if filter.wants(Agent::Codex) { codex_files(places.codex.as_deref()) } else { HashMap::new() };
    let from = Instant::now();
    let (db, problem) = if filter.wants(Agent::Opencode) { opencode::get(places.opencode.as_deref(), &|| (s.stop)() || from.elapsed() > s.patience) } else { Default::default() };
    let mut refs: Vec<(SessionRef, bool)> = s.sessions.iter().map(|r| (r.clone(), true)).collect();
    if s.all {
        let named: std::collections::HashSet<&str> = s.sessions.iter().map(|r| r.id.as_str()).collect();
        let other = |id: &String, a: Agent| SessionRef { id: id.clone(), agent: Some(a.name().into()), ..Default::default() };
        let claude = if filter.wants(Agent::Claude) { (places.listed)() } else { vec![] };
        let more = claude.into_iter().chain(codex.keys().map(|i| other(i, Agent::Codex))).chain(db.ids().map(|i| other(i, Agent::Opencode)));
        refs.extend(more.filter(|r| !named.contains(r.id.as_str())).map(|r| (r, false)));
    }
    // Cheapest first: most conversations are out before anything of them is opened.
    let place = |(r, listed): &(SessionRef, bool)| -> Option<Place> {
        let agent = Agent::of(r.agent.as_deref()).filter(|a| filter.wants(*a))?;
        let starts = |i: &String| r.id.get(..i.len()).is_some_and(|x| x.eq_ignore_ascii_case(i));
        if filter.without.contains(&r.id) || !filter.id.as_ref().is_none_or(starts) {
            return None;
        }
        let path = match agent {
            Agent::Codex => codex.get(&r.id).cloned(),
            Agent::Claude => (places.claude)(r),
            Agent::Opencode => None,
        };
        let changed = path.as_deref().and_then(stamp).map(|s| s.1).or_else(|| db.origins.get(&r.id)?.changed).or_else(|| db.talk(&r.id)?.last()?.message.at);
        let kept = filter.keep.contains(&r.id);
        if !kept && filter.since.is_some_and(|s| changed.is_some_and(|c| c < s)) {
            return None;
        }
        let mut r = r.clone();
        if !listed && agent != Agent::Claude {
            let o = path.as_deref().map(codex_origin).or_else(|| db.origins.get(&r.id).cloned()).unwrap_or_default();
            if o.helper {
                return None;
            }
            (r.cwd, r.name) = (o.cwd, o.name);
        } else if r.cwd.is_empty() && (filter.folder.is_some() || filter.within.is_some() || view.mask.is_some()) {
            r.cwd = path.as_deref().and_then(crate::history::cached_cwd).unwrap_or_default();
        }
        if !filter.within.as_ref().is_none_or(|f| below(&r.cwd, f)) {
            return None;
        }
        // From here on a folder and a name are texts like any other.
        r.cwd = view.text(r.cwd);
        r.name = r.name.map(|n| view.text(n));
        let out = !filter.folder.as_ref().is_none_or(|f| has(&r.cwd, f)) || r.name.as_ref().zip(filter.name.as_ref()).is_some_and(|(n, f)| !n.is_empty() && !has(n, f));
        (kept || !out).then_some(Place { r, listed: *listed, agent, path, changed })
    };
    let (mut found, placed) = spread(&refs, s.threads, s.stop, place);
    // When there is no time for all, the newest were read.
    found.sort_by_key(|p| std::cmp::Reverse(p.changed));
    let unreadable = Mutex::new(Vec::new());
    let one = |p: &Place| -> Option<Option<Match>> {
        let missed = |why: String| unreadable.lock().unwrap_or_else(|e| e.into_inner()).push(format!("{} {}: {why}", p.agent.name(), p.r.id));
        let found = match &p.path {
            Some(path) => match look_cached(path, p.agent, &q, view, s.stop) {
                Ok(f) => {
                    if f.partly {
                        missed(format!("a line longer than {} MB was left out", LINE_CAP >> 20));
                    }
                    f
                }
                Err(Missed::Stopped) => return None,
                Err(Missed::Unreadable(why)) => {
                    missed(why);
                    Found { partly: true, ..Default::default() }
                }
            },
            None => {
                let mut f = Found::default();
                db.talk(&p.r.id).filter(|_| p.agent == Agent::Opencode).into_iter().flatten().for_each(|m| f.look(&q, m.number, &m.message, view));
                f.best();
                f
            }
        };
        let mut r = p.r.clone();
        // The name is looked for in the whole file, which is too much where the limits were reached.
        if r.name.is_none() && p.agent == Agent::Claude && !found.partly {
            r.name = p.path.as_deref().and_then(|p| stamp(p).and_then(|(len, at)| crate::history::session_name(p, len, at))).map(|n| view.text(n));
        }
        let mut m = score(&q, &r, p.agent, p.path.as_deref(), found, p.changed);
        if let Some(m) = m.as_mut().filter(|_| !p.listed && p.agent != Agent::Claude) {
            m.entry = Some(crate::history::unlisted_entry(p.agent.name(), &r, p.changed.unwrap_or(0)));
        }
        Some(m)
    };
    let (looked, ended) = spread(&found, s.threads, s.stop, one);
    let complete = placed && ended && looked.len() == found.len() && problem != Some(Problem::Late);
    let mut out: Vec<Match> = looked.into_iter().flatten().collect();
    out.sort_by(|a: &Match, b: &Match| b.score.total_cmp(&a.score).then_with(|| a.session_id.cmp(&b.session_id)));
    let total = out.len();
    out.truncate(MAX_SESSIONS);
    let mut unreadable = unreadable.into_inner().unwrap_or_else(|e| e.into_inner());
    unreadable.sort();
    if problem == Some(Problem::Failed) {
        unreadable.insert(0, "opencode".into());
    }
    if unreadable.len() > UNREADABLE {
        let more = unreadable.len() - UNREADABLE;
        unreadable.truncate(UNREADABLE);
        unreadable.push(format!("{more} more"));
    }
    Outcome { matches: out, total, complete, unreadable, late: problem == Some(Problem::Late) }
}

// ── The tools of agents ──────────────────────────────────────────────────────

/// Longest search for an agent. What was found by then is the answer.
const DEADLINE: Duration = Duration::from_secs(10);

/// The agent that asks, as far as Muya knows it. Nothing of this is what the agent says itself.
pub struct Asker {
    /// Where it works.
    pub folder: Option<String>,
    /// Its own conversation, which has the words because it just asked for them. Empty: not known.
    pub own: Vec<String>,
    pub mask: Mask,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Searching {
    query: String,
    agent: Option<String>,
    folder: Option<String>,
    #[serde(default)]
    all_folders: bool,
    days: Option<u32>,
    #[serde(default)]
    tool_output: bool,
    limit: Option<usize>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Reading {
    session: String,
    message: Option<u64>,
    folder: Option<String>,
    #[serde(default)]
    all_folders: bool,
    #[serde(default)]
    tool_output: bool,
    limit: Option<usize>,
}

/// Which folders an agent asked for: a part of the path, all, or without an argument its own.
struct Scope {
    part: Option<String>,
    within: Option<Vec<String>>,
}

impl Scope {
    fn of(folder: Option<String>, all: bool, tool_output: bool, asker: &Asker) -> Result<Self, String> {
        let part = folder.map(|f| f.trim().trim_end_matches('/').to_owned());
        if part.as_ref().is_some_and(String::is_empty) {
            return Err("`folder` is a part of a path. `all_folders: true` is for every folder.".into());
        }
        let own = asker.folder.as_deref().map(|f| f.trim_end_matches('/')).filter(|f| !f.is_empty());
        // Without the values there is only a guess at what to mask: then nothing beyond what the agent gets anyway.
        let locked = asker.mask.store == Store::Locked;
        let elsewhere = |p: &String| !own.is_some_and(|o| has(o, p) || below(p, &[o.to_owned()]));
        if locked && (all || tool_output || own.is_none() || part.as_ref().is_some_and(elsewhere)) {
            return Err(LOCKED.into());
        }
        if !locked && (all || part.is_some()) {
            return Ok(Self { part, within: None });
        }
        let own = own
            .ok_or("Muya does not know in which folder you work, so it cannot search only there. Say which conversations you mean: `folder` with a part of the path, or `all_folders: true`.")?;
        let real = std::fs::canonicalize(own).ok().map(|p| p.to_string_lossy().into_owned()).filter(|r| r != own);
        Ok(Self { part, within: Some(std::iter::once(own.to_owned()).chain(real).collect()) })
    }

    fn text(&self, mask: &Mask) -> String {
        match (&self.part, &self.within) {
            // Not repeated: whether an echo comes back masked would tell something.
            (Some(_), _) => "the folders you named".into(),
            (_, Some(w)) => mask.hide(w[0].clone()),
            _ => "all folders".into(),
        }
    }
}

fn day_and_time(ms: Option<i64>) -> Value {
    ms.and_then(chrono::DateTime::from_timestamp_millis).map_or(Value::Null, |t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string().into())
}

const LOCKED: &str = "VAULT_LOCKED: The Password Store is locked, so its values cannot be masked. Until it is open an agent gets only the conversations from its own folder, \
    without `all_folders`, another `folder` or `tool_output`. Ask the operator to unlock it in Muya's Password Store tab.";

/// What every answer says about itself, so that an agent nobody watches knows what it did not get.
fn finish(mut answer: Value, mut notes: Vec<String>, scope: &Scope, mask: &Mask) -> Value {
    answer["scope"] = scope.text(mask).into();
    if mask.store != Store::Open {
        answer["masking"] = "patterns".into();
        notes.push(match mask.store {
            Store::Locked => "The Password Store is locked, so only texts that look like keys were masked, and `all_folders`, another `folder` and `tool_output` are refused. The operator can unlock it.",
            _ => "This Mac has no Password Store, so only texts that look like keys were masked.",
        }.into());
    }
    answer["notes"] = notes.into();
    answer
}

/// `search_history`. `gone`: nobody waits for the answer any more.
pub fn tool_search(args: Value, asker: &Asker, gone: &AtomicBool) -> Result<Value, String> {
    let a: Searching = serde_json::from_value(args).map_err(|e| e.to_string())?;
    if terms(&a.query).is_empty() {
        return Err("`query` needs a word of at least two letters.".into());
    }
    let agent = a.agent.as_deref().map(|x| Agent::of(Some(x)).ok_or("`agent` is claude, codex or opencode.")).transpose()?;
    let scope = Scope::of(a.folder, a.all_folders, a.tool_output, asker)?;
    let end = Instant::now() + DEADLINE;
    let filter = Filter {
        agent: agent.map(|x| x.name().to_owned()), folder: scope.part.clone(), within: scope.within.clone(), without: asker.own.clone(),
        since: a.days.map(|d| chrono::Utc::now().timestamp_millis() - i64::from(d) * 86_400_000), ..Default::default()
    };
    let places = Places::of_user();
    // Only Codex itself knows the names of its conversations. Without them they are found all the same, by their files.
    let listed = if filter.wants(Agent::Codex) { crate::history::list_session_history_for(&["codex".to_owned()]).ok() } else { Some(vec![]) };
    let unnamed = filter.wants(Agent::Codex) && !(listed.is_some() && crate::codex::listed()) && !codex_files(places.codex.as_deref()).is_empty();
    let named = listed.unwrap_or_default();
    let sessions: Vec<SessionRef> = named.into_iter().map(|e| SessionRef { id: e.session_id, cwd: e.cwd, path: None, agent: Some(e.agent), name: e.name }).collect();
    let view = View { mask: Some(&asker.mask), tools: if a.tool_output { Tools::All } else { Tools::None } };
    let stop = || gone.load(Ordering::Relaxed) || Instant::now() >= end;
    let found = search_in(&places, &Search { query: &a.query, sessions: &sessions, all: true, filter: &filter, view: &view, threads: 4, patience: DEADLINE / 2, stop: &stop });
    let limit = a.limit.unwrap_or(10).clamp(1, 50);
    let sessions: Vec<Value> = found.matches.iter().take(limit).map(|m| {
        serde_json::json!({
            "session": m.session_id, "agent": m.agent, "name": m.name, "folder": m.cwd, "last": day_and_time(m.changed), "hits": m.match_count,
            "passages": m.passages.iter().map(|p| serde_json::json!({ "message": p.message, "who": p.role, "when": day_and_time(p.at), "text": p.snippet })).collect::<Vec<_>>(),
        })
    }).collect();
    let mut notes = Vec::new();
    if scope.within.is_some() {
        notes.push("Only conversations from your own folder were searched. `all_folders: true` searches all, `folder` those with a part of a path.".to_owned());
    }
    if unnamed {
        notes.push("Codex did not list its conversations, so their names were not searched and are missing or old.".into());
    }
    if !a.tool_output {
        notes.push("What tools were given and answered was not searched. `tool_output: true` includes it.".into());
    }
    if found.late {
        notes.push("The conversations of OpenCode were still being read, so new ones can be missing. Ask again in a moment.".into());
    }
    if !found.complete {
        notes.push("There was no time for all conversations; the newest were read first, and `more` is not known. Ask again: what was read is remembered. `folder`, `days` or `agent` make it faster.".into());
    }
    if !found.unreadable.is_empty() {
        notes.push("What `unreadable` names was not searched, or only in part or as it was before: a match there would be missing.".into());
    }
    if asker.own.is_empty() {
        notes.push("Muya does not know which conversation is yours, so it can be among the results.".into());
    }
    let more = if found.complete { found.total.saturating_sub(limit).into() } else { Value::Null };
    let mut answer = serde_json::json!({ "sessions": sessions, "more": more, "complete": found.complete });
    if !found.unreadable.is_empty() {
        answer["unreadable"] = found.unreadable.into();
    }
    Ok(finish(answer, notes, &scope, &asker.mask))
}

/// `read_history`. `gone` as for `tool_search`.
pub fn tool_read(args: Value, asker: &Asker, gone: &AtomicBool) -> Result<Value, String> {
    let a: Reading = serde_json::from_value(args).map_err(|e| e.to_string())?;
    if !crate::history::safe_session_id(&a.session) {
        return Err("`session` is the id from search_history.".into());
    }
    let scope = Scope::of(a.folder, a.all_folders, a.tool_output, asker)?;
    let from = Instant::now();
    let stop = || gone.load(Ordering::Relaxed) || from.elapsed() >= DEADLINE;
    let may = |cwd: &str| {
        let ok = scope.within.as_ref().is_none_or(|w| below(cwd, w)) && scope.part.as_ref().is_none_or(|p| has(&asker.mask.hide(cwd.to_owned()), p));
        ok.then_some(()).ok_or_else(|| match asker.mask.store {
            Store::Locked => LOCKED.into(),
            _ => format!("This conversation is not from {}. `all_folders: true` reads it all the same.", scope.text(&asker.mask)),
        })
    };
    let (places, view) = (Places::of_user(), View { mask: Some(&asker.mask), tools: if a.tool_output { Tools::All } else { Tools::None } });
    let limit = a.limit.unwrap_or(20).clamp(1, 100);
    let mut found = Err(NOT_THERE.to_owned());
    for agent in [Agent::Claude, Agent::Codex, Agent::Opencode] {
        match around_in(&places, &SessionRef { id: a.session.clone(), agent: Some(agent.name().into()), ..Default::default() }, a.message, limit, &view, &may, &stop) {
            Err(None) => continue,
            Err(Some(e)) => found = Err(e),
            Ok(r) => found = Ok((agent, r)),
        }
        break;
    }
    let (agent, r) = found?;
    let messages: Vec<Value> = r.messages.iter().map(|t| serde_json::json!({ "message": t.message, "who": t.role, "when": day_and_time(t.at), "text": t.text })).collect();
    let mut notes = Vec::new();
    if r.left_out > 0 {
        notes.push(format!("{} messages with what tools were given or answered were left out here. `tool_output: true` includes them.", r.left_out));
    }
    match r.problem {
        Some(Problem::Failed) => notes.push("The database of OpenCode could not be read, so this is the conversation as it was before.".into()),
        Some(Problem::Late) => notes.push("The database of OpenCode was still being read, so this is the conversation as it was before. Ask again in a moment.".into()),
        None => {}
    }
    if r.skipped {
        notes.push(format!("A line longer than {} MB was left out.", LINE_CAP >> 20));
    }
    let answer = serde_json::json!({ "session": a.session, "agent": agent.name(), "messages": messages, "earlier": r.earlier, "later": r.later });
    Ok(finish(answer, notes, &scope, &asker.mask))
}

fn score(q: &Query, r: &SessionRef, agent: Agent, path: Option<&Path>, f: Found, changed: Option<i64>) -> Option<Match> {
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
    /// Messages of tools in between that are not shown.
    #[serde(skip)]
    left_out: usize,
    /// It is from OpenCode, and not known to be as it is now.
    #[serde(skip)]
    problem: Option<Problem>,
    /// A line was too long.
    #[serde(skip)]
    skipped: bool,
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
    let view = View { mask: None, tools: Tools::Asked };
    let mut out = around_in(&places, r, message, limit.clamp(1, 400), &view, &|_| Ok(()), &|| false).map_err(|e| e.unwrap_or_else(|| NOT_THERE.into()))?;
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
    let from = Instant::now();
    match Agent::of(r.agent.as_deref()) {
        Some(Agent::Opencode) => opencode::get(places.opencode.as_deref(), &|| from.elapsed() > PATIENCE).0.talk(&r.id).into_iter().flatten().for_each(|m| hits.look(q, m.number, &m.message)),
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

/// How long the page waits for OpenCode's database.
const PATIENCE: Duration = Duration::from_secs(20);
const NOT_THERE: &str = "There is no stored conversation with this id.";

/// `may`: whether a conversation from this folder may be read at all. An error of `None`: there is no such conversation.
fn around_in(places: &Places, r: &SessionRef, message: Option<u64>, limit: usize, view: &View, may: &dyn Fn(&str) -> Result<(), String>, stop: &dyn Fn() -> bool) -> Result<Around, Option<String>> {
    let agent = Agent::of(r.agent.as_deref()).ok_or_else(|| Some("Unknown agent.".to_owned()))?;
    let before = message.map_or(limit, |_| limit / 2);
    let after = limit - before.min(limit);
    let left_out = std::cell::Cell::new(0);
    let wanted = |n: u64, m: &Message| {
        let w = m.role != Role::Tool || view.tools == Tools::All || (view.tools == Tools::Asked && Some(n) == message);
        left_out.set(left_out.get() + usize::from(!w));
        w
    };
    let turn = |n: u64, m: Message| turn(n, Message { text: view.text(m.text), ..m }, Some(n) == message);
    let mut out = Around::default();
    if agent == Agent::Opencode {
        let from = Instant::now();
        let patience = if view.mask.is_some() { DEADLINE / 2 } else { PATIENCE };
        let (db, problem) = opencode::get(places.opencode.as_deref(), &|| stop() || from.elapsed() > patience);
        let Some(all) = db.talk(&r.id) else {
            return Err(problem.map(|p| if p == Problem::Late { "The conversations of OpenCode are still being read. Try again." } else { "The database of OpenCode could not be read." }.into()));
        };
        may(db.origins.get(&r.id).map_or("", |o| o.cwd.as_str())).map_err(Some)?;
        let at = message.map_or(all.len(), |n| all.partition_point(|m| m.number < n));
        let (from, to) = (at.saturating_sub(before), (at + after).min(all.len()));
        out.messages = all[from..to].iter().map(|m| turn(m.number, m.message.clone())).collect();
        (out.earlier, out.later, out.problem) = (from > 0, to < all.len(), problem);
        return Ok(out);
    }
    let path = file_of(places, agent, r).ok_or(None)?;
    may(&if agent == Agent::Codex { codex_origin(&path).cwd } else { crate::history::cached_cwd(&path).unwrap_or_default() }).map_err(Some)?;
    // The operator may open what is too large to be searched.
    if view.mask.is_some() && std::fs::metadata(&path).is_ok_and(|m| m.len() > FILE_CAP) {
        return Err(Some(format!("The conversation is larger than {} MB, which is too much to read.", FILE_CAP >> 20)));
    }
    let late = || Err(Some("There was no time to read this conversation to the place you asked for.".to_owned()));
    // Only the places of the earlier lines are kept: one line can be many megabytes.
    let mut earlier: Vec<(u64, u64, usize)> = Vec::new();
    let mut later = Vec::new();
    out.skipped = lines(&path, |number, place, line| {
        if stop() {
            return false;
        }
        if message.is_none_or(|m| number < m) {
            earlier.push((number, place, line.len()));
            return true;
        }
        for m in agent.messages(line).into_iter().filter(|m| wanted(number, m)) {
            if later.len() == after {
                out.later = true;
                return false;
            }
            later.push(turn(number, m));
        }
        true
    }).map_err(|e| format!("The conversation could not be read: {e}"))?;
    if stop() {
        return late();
    }
    let mut f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
    let mut first: Vec<Turn> = Vec::new();
    for (number, place, len) in earlier.into_iter().rev() {
        if stop() {
            return late();
        }
        let mut line = vec![0; len];
        if f.seek(SeekFrom::Start(place)).and_then(|_| f.read_exact(&mut line)).is_err() {
            break;
        }
        for m in agent.messages(&line).into_iter().rev().filter(|m| wanted(number, m)) {
            if first.len() == before {
                out.earlier = true;
                break;
            }
            first.push(turn(number, m));
        }
        if out.earlier {
            break;
        }
    }
    first.reverse();
    first.append(&mut later);
    (out.messages, out.left_out) = (first, left_out.get());
    Ok(out)
}

#[cfg(test)]
#[path = "history_search_tests.rs"]
mod tests;

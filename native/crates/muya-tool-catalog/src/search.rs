//! Okapi BM25 over catalog entries (D2): k1 = 1.2, b = 0.75, one weighted term frequency per document (name x3,
//! schema property names x2, description x1) before saturation, a fixed stop list, a query-side synonym table.
//! Deterministic: scores are compared with `total_cmp` and ties keep catalog order.

use std::collections::HashMap;

use crate::entry::CatalogEntry;

const K1: f64 = 1.2;
const B: f64 = 0.75;

const STOP: [&str; 23] = [
    "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "in", "is", "it", "my", "of", "on", "or", "that",
    "the", "this", "to", "what", "with",
];

/// Query-side synonyms (D2): a query word also searches for the words listed. Word to word, never to a tool id;
/// some target words (`scp`, `usage`, `compact`, `revoke`, `broadcast`) are tokens of tool names.
const SYNONYMS: &[(&str, &[&str])] = &[
    ("execute", &["run", "command"]),
    ("exec", &["run", "command"]),
    ("running", &["run", "list"]),
    ("shell", &["command", "terminal"]),
    ("machine", &["server", "host"]),
    ("machines", &["server", "host"]),
    ("host", &["server"]),
    ("hosts", &["server"]),
    ("box", &["server"]),
    ("remotely", &["ssh", "remote"]),
    ("password", &["secret"]),
    ("passwords", &["secret"]),
    ("credential", &["secret"]),
    ("credentials", &["secret"]),
    ("token", &["secret"]),
    ("passphrase", &["secret"]),
    ("store", &["add"]),
    ("save", &["add"]),
    ("saved", &["stored", "list"]),
    ("create", &["add", "new"]),
    ("register", &["add", "new"]),
    ("new", &["add"]),
    ("copy", &["scp"]),
    ("upload", &["scp"]),
    ("download", &["scp"]),
    ("transfer", &["scp"]),
    ("folder", &["recursive"]),
    ("message", &["send"]),
    ("tell", &["send"]),
    ("notify", &["send"]),
    ("text", &["send"]),
    ("type", &["send"]),
    ("job", &["schedule"]),
    ("jobs", &["schedule"]),
    ("scheduled", &["schedule"]),
    ("cron", &["schedule"]),
    ("timer", &["schedule"]),
    ("recurring", &["schedule"]),
    ("mac", &["bridge", "peer"]),
    ("computer", &["bridge", "peer"]),
    ("laptop", &["bridge", "peer"]),
    ("pair", &["bridge"]),
    ("paired", &["bridge"]),
    ("pairing", &["bridge"]),
    ("delete", &["remove"]),
    ("erase", &["remove"]),
    ("drop", &["remove"]),
    ("unpair", &["revoke"]),
    ("tab", &["terminal"]),
    ("tabs", &["terminal"]),
    ("console", &["terminal"]),
    ("quota", &["usage", "limits"]),
    ("limit", &["usage"]),
    ("shrink", &["compact"]),
    ("compress", &["compact"]),
    ("api", &["http", "request"]),
    ("web", &["http", "url"]),
    ("url", &["http"]),
    ("fetch", &["http", "request"]),
    ("everything", &["broadcast", "every"]),
    ("all", &["broadcast", "every"]),
    ("worker", &["session"]),
    ("workers", &["session"]),
    ("agent", &["session"]),
    ("start", &["open"]),
    ("launch", &["open"]),
    ("board", &["plan", "kanban"]),
    ("history", &["runs", "past"]),
    ("off", &["enabled"]),
    ("disable", &["enabled"]),
    ("enable", &["enabled"]),
    ("pause", &["enabled"]),
    ("conversation", &["read", "recent"]),
    ("see", &["list", "read"]),
    ("show", &["list", "read"]),
    ("which", &["list"]),
];

/// Lowercased runs of ASCII letters and digits; every other character separates (`_` included).
pub fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            cur.push(c.to_ascii_lowercase());
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The query terms: tokens minus stop words, each followed by its synonyms, without repeats.
fn query_terms(query: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut push = |t: &str| {
        if !terms.iter().any(|x| x == t) {
            terms.push(t.to_string());
        }
    };
    for tok in tokenize(query).into_iter().filter(|t| !STOP.contains(&t.as_str())) {
        push(&tok);
        if let Some((_, syn)) = SYNONYMS.iter().find(|(w, _)| *w == tok) {
            for s in *syn {
                push(s);
            }
        }
    }
    terms
}

struct Doc {
    tf: HashMap<String, f64>,
    len: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub index: usize,
    pub score: f64,
}

pub fn weak_hits(hits: &[Hit]) -> bool {
    hits.len() < 3 || hits[0].score < 4.0
}

const MODEL_CANDIDATES: usize = 20;

/// Give the model a wider pool when keywords find fewer than five matches.
pub fn model_candidates<'a>(entries: &'a [CatalogEntry], hits: &[Hit]) -> Vec<&'a CatalogEntry> {
    if hits.len() < 5 {
        entries.iter().take(300).collect()
    } else {
        hits.iter().take(MODEL_CANDIDATES).map(|hit| &entries[hit.index]).collect()
    }
}

/// A BM25 index over a list of entries; built from any `&[CatalogEntry]` (the sidecar builds it lazily).
pub struct Index {
    docs: Vec<Doc>,
    df: HashMap<String, usize>,
    avg_len: f64,
}

impl Index {
    pub fn new(entries: &[CatalogEntry]) -> Index {
        let mut docs = Vec::with_capacity(entries.len());
        let mut df: HashMap<String, usize> = HashMap::new();
        for e in entries {
            let mut tf: HashMap<String, f64> = HashMap::new();
            let mut len = 0.0;
            let mut add = |text: &str, w: f64, tf: &mut HashMap<String, f64>| {
                for t in tokenize(text) {
                    *tf.entry(t).or_insert(0.0) += w;
                    len += w;
                }
            };
            add(&e.name, 3.0, &mut tf);
            if let Some(props) = e.input_schema["properties"].as_object() {
                for k in props.keys() {
                    add(k, 2.0, &mut tf);
                }
            }
            add(&e.description, 1.0, &mut tf);
            for t in tf.keys() {
                *df.entry(t.clone()).or_insert(0) += 1;
            }
            docs.push(Doc { tf, len });
        }
        let avg_len = if docs.is_empty() { 0.0 } else { docs.iter().map(|d| d.len).sum::<f64>() / docs.len() as f64 };
        Index { docs, df, avg_len }
    }

    /// Entry positions, best first, at most `limit`; only entries that match a query term are returned.
    pub fn search(&self, query: &str, limit: usize) -> Vec<usize> {
        self.ranked(query, limit).into_iter().map(|hit| hit.index).collect()
    }

    /// The same ranking with BM25 scores, for the model-search confidence rule.
    pub fn ranked(&self, query: &str, limit: usize) -> Vec<Hit> {
        let terms = query_terms(query);
        if terms.is_empty() || self.docs.is_empty() {
            return Vec::new();
        }
        let n = self.docs.len() as f64;
        let mut scored: Vec<(f64, usize)> = Vec::new();
        for (i, d) in self.docs.iter().enumerate() {
            let mut score = 0.0;
            for t in &terms {
                let Some(&f) = d.tf.get(t) else { continue };
                let df = *self.df.get(t).unwrap_or(&0) as f64;
                let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
                score += idf * f * (K1 + 1.0) / (f + K1 * (1.0 - B + B * d.len / self.avg_len));
            }
            if score > 0.0 {
                scored.push((score, i));
            }
        }
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        scored.into_iter().take(limit).map(|(score, index)| Hit { index, score }).collect()
    }
}

/// The text a query is cut to (500 characters, PRD §7.1 rules).
pub fn clip_query(q: &str) -> String {
    q.chars().take(500).collect()
}

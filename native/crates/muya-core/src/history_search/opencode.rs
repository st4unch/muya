//! OpenCode's database, read with the system's `sqlite3`. It is kept in memory; a change reads only the conversations that changed.
use super::{Message, Origin, Role};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::Duration;

pub(super) struct Stored {
    pub number: u64,
    pub message: Message,
}

/// What shows that a conversation changed: how many rows, how long, the last time in them, and when its program last touched it.
type Sign = (u64, u64, u64, i64);

/// Since 2.x messages are in `session_message`; what was said before that is only in `message` and `part`.
#[derive(Default, Clone)]
struct Form {
    talks: HashMap<String, Arc<Vec<Stored>>>,
    signs: HashMap<String, Sign>,
}

#[derive(Default, Clone)]
pub(super) struct Database {
    forms: [Form; 2],
    pub origins: HashMap<String, Origin>,
}

impl Database {
    pub fn talk(&self, id: &str) -> Option<&Vec<Stored>> {
        self.forms.iter().find_map(|f| f.talks.get(id)).map(|t| &**t)
    }

    pub fn ids(&self) -> impl Iterator<Item = &String> {
        self.forms[0].talks.keys().chain(self.forms[1].talks.keys().filter(|i| !self.forms[0].talks.contains_key(*i)))
    }
}

/// How one of the two forms is read. A text that is not JSON must not cost the others, so it is asked first.
struct Sql {
    tables: &'static [&'static str],
    sessions: &'static str,
    signs: &'static str,
    /// `{of}` becomes the condition for single conversations.
    rows: &'static str,
}

const FORMS: [Sql; 2] = [
    Sql {
        tables: &["session_message"],
        sessions: "session_v2",
        signs: "select session_id s, count(*) n, sum(length(data)) l, max(time_created) t from session_message group by session_id",
        rows: "select session_id s, seq n, type r, time_created t, case type when 'user' then json_extract(data,'$.text') else \
               (select group_concat(json_extract(j.value,'$.text'), char(10)) from json_each(data,'$.content') j where json_extract(j.value,'$.type')='text') end x \
               from (select session_id, seq, type, time_created, case when json_valid(data) then data else '{}' end data from session_message where type in ('user','assistant'){of}) \
               order by session_id, seq",
    },
    Sql {
        tables: &["message", "part"],
        sessions: "session",
        signs: "select s, sum(n) n, sum(l) l, max(t) t from (select session_id s, 1 n, length(data) l, time_created t from part union all \
                select session_id, 1, length(data), 0 from message) group by s",
        rows: "select session_id s, row_number() over (partition by session_id order by time_created, id) n, json_extract(m,'$.role') r, time_created t, json_extract(p,'$.text') x \
               from (select p.session_id, p.id, p.time_created, case when json_valid(m.data) then m.data else '{}' end m, case when json_valid(p.data) then p.data else '{}' end p \
               from part p join message m on m.id = p.message_id where 1{of}) where json_extract(p,'$.type')='text' order by session_id, n",
    },
];

/// More changed conversations than this are read with all the others.
const SINGLE: usize = 200;
const LIMIT: Duration = Duration::from_secs(60);
/// Most that one question to the database may bring: it is all in memory at once.
const MOST: u64 = 128 * 1024 * 1024;

pub(super) fn path() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| Some(dirs_next::home_dir()?.join(".local/share")))?;
    Some(data.join("opencode/opencode.db")).filter(|p| p.is_file())
}

fn rows(db: &Path, sql: &str) -> Result<Vec<Value>, String> {
    let mut c = std::process::Command::new("/usr/bin/sqlite3");
    c.args(["-readonly", "-init", "/dev/null", "-cmd", ".timeout 1000", "-json"]).arg(db).arg(sql);
    let out = crate::opencode::output_within(&mut c, LIMIT, MOST).map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("{}: {}", out.status, String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or_default()));
    }
    // Nothing found is written as nothing.
    if out.stdout.trim_ascii().is_empty() {
        return Ok(vec![]);
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}

fn load(db: &Path, before: &Database) -> Result<Database, String> {
    let tables: HashSet<String> = rows(db, "select name from sqlite_master where type in ('table','view')")?.iter().filter_map(|r| r["name"].as_str().map(str::to_owned)).collect();
    let mut all = Database::default();
    for (sql, (form, before)) in FORMS.iter().zip(all.forms.iter_mut().zip(&before.forms)) {
        if tables.contains(sql.sessions) {
            for r in rows(db, &format!("select id, directory d, title t, parent_id p, time_updated u from {}", sql.sessions))? {
                let Some(id) = r["id"].as_str() else { continue };
                let text = |k: &str| r[k].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                all.origins.entry(id.into()).or_insert(Origin { cwd: text("d").unwrap_or_default(), name: text("t"), changed: r["u"].as_i64(), helper: r["p"].is_string() });
            }
        }
        // An older or newer OpenCode has only one of the two.
        if !sql.tables.iter().all(|t| tables.contains(*t)) {
            continue;
        }
        for r in rows(db, sql.signs)? {
            let Some(id) = r["s"].as_str() else { continue };
            let n = |k: &str| r[k].as_u64().unwrap_or(0);
            form.signs.insert(id.into(), (n("n"), n("l"), n("t"), all.origins.get(id).and_then(|o| o.changed).unwrap_or(0)));
        }
        form.talks = before.talks.iter().filter(|(i, _)| form.signs.contains_key(*i)).map(|(i, t)| (i.clone(), t.clone())).collect();
        let changed: Vec<&String> = form.signs.iter().filter(|(i, s)| before.signs.get(*i) != Some(s)).map(|(i, _)| i).collect();
        if changed.is_empty() {
            continue;
        }
        let of = if changed.len() > SINGLE { String::new() } else {
            let ids: Vec<String> = changed.iter().map(|i| format!("'{}'", i.replace('\'', "''"))).collect();
            format!(" and {}session_id in ({})", if sql.tables.len() > 1 { "p." } else { "" }, ids.join(","))
        };
        let mut found: HashMap<String, Vec<Stored>> = HashMap::new();
        for r in rows(db, &sql.rows.replace("{of}", &of))? {
            let (Some(s), Some(number), Some(text)) = (r["s"].as_str(), r["n"].as_u64(), r["x"].as_str()) else { continue };
            let role = if r["r"] == "user" { Role::of_user(text) } else { Role::Assistant };
            if !text.trim().is_empty() {
                found.entry(s.into()).or_default().push(Stored { number, message: Message { role, at: r["t"].as_i64(), text: text.into() } });
            }
        }
        for id in changed {
            match found.remove(id) {
                Some(t) => drop(form.talks.insert(id.clone(), Arc::new(t))),
                None => drop(form.talks.remove(id)),
            }
        }
    }
    Ok(all)
}

/// Size and time of the database and of its log.
type Stamp = [Option<(u64, i64)>; 2];

#[derive(Default)]
struct Kept {
    stamp: Option<Stamp>,
    data: Arc<Database>,
    /// Counts the readings that ended.
    round: u64,
    reading: bool,
    failed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Problem {
    /// It could not be read. What was read before is still there.
    Failed,
    /// It is being read, and this caller did not wait for the end.
    Late,
}

/// The database as it is now. Who comes while it is being read waits for that reading instead of starting one, until `stop`.
pub(super) fn get(db: Option<&Path>, stop: &dyn Fn() -> bool) -> (Arc<Database>, Option<Problem>) {
    static KEPT: LazyLock<Mutex<HashMap<PathBuf, Kept>>> = LazyLock::new(Default::default);
    static READ: Condvar = Condvar::new();
    let Some(db) = db else { return Default::default() };
    let now: Stamp = ["", "-wal"].map(|s| super::stamp(Path::new(&format!("{}{s}", db.display()))));
    if now[0].is_none() {
        return Default::default();
    }
    let mut all = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let kept = all.entry(db.into()).or_default();
    if !kept.reading {
        if kept.stamp == Some(now) {
            return (kept.data.clone(), None);
        }
        kept.reading = true;
        let (db, before) = (db.to_path_buf(), kept.data.clone());
        // On a thread of its own: it goes on for the next caller when this one is gone.
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(|| load(&db, &before)).unwrap_or_else(|_| Err("stopped".into()));
            if let Err(e) = &r {
                crate::debuglog::log(&format!("history: the database of OpenCode could not be read: {e}"));
            }
            let mut all = KEPT.lock().unwrap_or_else(|e| e.into_inner());
            let kept = all.entry(db).or_default();
            (kept.reading, kept.failed, kept.round) = (false, r.is_err(), kept.round + 1);
            if let Ok(d) = r {
                (kept.stamp, kept.data) = (Some(now), Arc::new(d));
            }
            READ.notify_all();
        });
    }
    let round = kept.round;
    loop {
        if let Some(k) = all.get(db) {
            if k.round != round {
                return (k.data.clone(), k.failed.then_some(Problem::Failed));
            }
            if stop() {
                return (k.data.clone(), Some(Problem::Late));
            }
        }
        all = READ.wait_timeout(all, Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()).0;
    }
}

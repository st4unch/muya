//! What a session is told about the work it handed over (docs/prd-background-agent-notify.md): the reason, the text, and whose it is.
//! The record is the queue: a notice is on disk before anyone tries to deliver it, and stays there until its end is known.

use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_NAME: usize = 64;
/// Names in one line; the others are counted.
const MAX_NAMES: usize = 5;
/// An answer whose write was never reported does not hold a notice for longer.
const ANSWER_LOST: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    /// An agent's turn, or a crew run, is over.
    #[default]
    Finished,
    Failed,
    Waiting,
    Interrupted,
}

/// A notice that has not reached its owner yet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Due {
    pub reason: Reason,
    /// When it became due. Also its name: a later notice of the same agent has a later one.
    pub since_ms: u64,
    /// The operator got a notification about it.
    pub told: bool,
    /// Muya began to type or push it, so it must not go that way again. Written before the first key.
    pub sent: bool,
    /// When it went out with the answer of a tool; 0 = never.
    pub attached_ms: u64,
}

impl Due {
    pub fn new(reason: Reason, before: Option<&Due>) -> Self {
        Self { reason, since_ms: super::manager::now_ms().max(before.map_or(0, |b| b.since_ms + 1)), ..Self::default() }
    }
}

/// The tab of the session that started something, as it was at that moment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OwnerTab {
    /// The uuid of the tab. Its number can come again after a cold start of the terminal service.
    pub tab: String,
    /// "claude", "codex" or "opencode".
    pub program: String,
    /// The agent program, never the shell of the tab.
    pub pid: i32,
    /// Seconds since the epoch: pids are reused.
    pub started: i64,
    /// Empty = not known.
    pub conversation: String,
}

impl OwnerTab {
    /// Whether the session in `now` is the one that this describes.
    pub fn is(&self, now: &OwnerTab) -> bool {
        if self.tab.is_empty() || self.tab != now.tab || self.program != now.program {
            return false;
        }
        if !self.conversation.is_empty() && !now.conversation.is_empty() {
            return self.conversation == now.conversation;
        }
        self.pid > 1 && (self.pid, self.started) == (now.pid, now.started)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Agent,
    Crew,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Crew => "crew",
        }
    }
}

/// A due notice with what is needed to deliver it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub kind: Kind,
    pub id: String,
    /// As its owner wrote it. Only [`clean`] makes it fit for a text.
    pub name: String,
    pub owner: String,
    pub owner_name: String,
    pub tab: OwnerTab,
    pub due: Due,
    /// Its owner waits for the state, or is being answered with it right now.
    pub reading: bool,
}

impl Notice {
    pub fn key(&self) -> Key {
        Key { kind: self.kind, id: self.id.clone(), since_ms: self.due.since_ms }
    }
}

/// One notice, and not a later one about the same agent.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    pub kind: Kind,
    pub id: String,
    pub since_ms: u64,
}

/// What goes out with the answer of a tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attached {
    pub text: String,
    pub keys: Vec<Key>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// It reached its owner, or its owner needs it no more.
    Ended,
    Sent(bool),
    Told,
    Attached,
}

impl Change {
    /// `false`: that notice is no longer there.
    pub(super) fn on(self, due: &mut Option<Due>, since_ms: u64) -> bool {
        let Some(d) = due.as_mut().filter(|d| d.since_ms == since_ms) else { return false };
        match self {
            Self::Ended => *due = None,
            Self::Sent(yes) => d.sent = yes,
            Self::Told => d.told = true,
            Self::Attached => d.attached_ms = super::manager::now_ms(),
        }
        true
    }
}

/// A name that cannot act as anything else: letters and digits of any script, space, `.`, `_` and `-`.
pub fn clean(name: &str) -> String {
    // These count as letters and show nothing.
    let blank = |c: char| matches!(c, '\u{115f}' | '\u{1160}' | '\u{3164}' | '\u{ffa0}');
    name.trim().chars().take(MAX_NAME).map(|c| if (c.is_alphanumeric() && !blank(c)) || " ._-".contains(c) { c } else { '_' }).collect()
}

/// The one line for all of `of`, which has at least one.
pub fn line(of: &[Notice]) -> String {
    if let [n] = of {
        let (id, name) = (clean(&n.id), clean(&n.name));
        return match n.kind {
            Kind::Agent => {
                let how = match n.due.reason {
                    Reason::Finished => "finished",
                    Reason::Failed => "failed",
                    Reason::Waiting => "needs the operator",
                    Reason::Interrupted => "was interrupted by a restart of Muya",
                };
                format!("[Muya] Background agent \"{name}\" ({id}) {how}. Read it with read_background_agents.")
            }
            Kind::Crew => format!("[Muya] Crew run {id} of \"{name}\" {}. Read it with read_crew_run.", if n.due.reason == Reason::Finished { "is done" } else { "needs an answer" }),
        };
    }
    let mut names: Vec<String> = of.iter().take(MAX_NAMES).map(|n| format!("\"{}\"", clean(&n.name))).collect();
    let more = of.len() - names.len();
    let last = if more > 0 { format!("{more} more") } else { names.pop().unwrap_or_default() };
    format!("[Muya] {} and {last} have stopped or need attention. Read them with read_background_agents or read_crew_run.", names.join(", "))
}

/// Answers on their way to an owner. They end the notice once they were written, and hold it until then.
#[derive(Default)]
pub(super) struct Answers(Mutex<Vec<(String, u64, Instant)>>);

impl Answers {
    fn list(&self) -> std::sync::MutexGuard<'_, Vec<(String, u64, Instant)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn begin(&self, id: &str, since_ms: u64) {
        self.list().push((id.into(), since_ms, Instant::now()));
    }

    pub(super) fn has(&self, id: &str) -> bool {
        let mut l = self.list();
        l.retain(|a| a.2.elapsed() < ANSWER_LOST);
        l.iter().any(|a| a.0 == id)
    }

    /// The notice that the answer about `id` was for.
    pub(super) fn end(&self, id: &str) -> Option<u64> {
        let mut l = self.list();
        let i = l.iter().position(|a| a.0 == id)?;
        Some(l.remove(i).1)
    }
}

/// Wakes whoever delivers. It may be called with a lock held, so it must not call back.
#[derive(Default)]
pub(super) struct Bell(std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>);

impl Bell {
    pub(super) fn set(&self, f: impl Fn() + Send + Sync + 'static) {
        let _ = self.0.set(Box::new(f));
    }

    pub(super) fn ring(&self) {
        if let Some(f) = self.0.get() {
            f();
        }
    }
}

/// `pid` and the processes above it, nearest first.
pub fn ancestors(pid: i32) -> Vec<i32> {
    crate::broker::ancestors_via(pid, crate::broker::parent_of)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(kind: Kind, name: &str, reason: Reason) -> Notice {
        Notice { kind, id: "00ab".into(), name: name.into(), owner: "s".into(), owner_name: String::new(), tab: OwnerTab::default(), due: Due { reason, ..Due::default() }, reading: false }
    }

    #[test]
    fn a_name_cannot_carry_anything_but_a_name() {
        assert_eq!(clean("Çağrı 検査 v1.2_a-b"), "Çağrı 検査 v1.2_a-b");
        assert_eq!(clean("a\"; rm -rf /\n\r\u{1b}[31m"), "a__ rm -rf _____31m");
        for c in ['\u{202e}', '\u{2066}', '\u{200b}', '\u{feff}', '\u{3164}', '\u{115f}', '\u{ffa0}', '\u{7}', '\u{a0}', '@', '/', '`', '$', '<'] {
            assert_eq!(clean(&format!("a{c}b")), "a_b", "{:x}", c as u32);
        }
        assert_eq!(clean(&"é".repeat(200)).chars().count(), 64);
    }

    #[test]
    fn the_texts_are_the_fixed_ones() {
        let agent = |r| line(&[notice(Kind::Agent, "one", r)]);
        assert_eq!(agent(Reason::Finished), "[Muya] Background agent \"one\" (00ab) finished. Read it with read_background_agents.");
        assert_eq!(agent(Reason::Failed), "[Muya] Background agent \"one\" (00ab) failed. Read it with read_background_agents.");
        assert_eq!(agent(Reason::Waiting), "[Muya] Background agent \"one\" (00ab) needs the operator. Read it with read_background_agents.");
        assert_eq!(agent(Reason::Interrupted), "[Muya] Background agent \"one\" (00ab) was interrupted by a restart of Muya. Read it with read_background_agents.");
        assert_eq!(line(&[notice(Kind::Crew, "Dev", Reason::Finished)]), "[Muya] Crew run 00ab of \"Dev\" is done. Read it with read_crew_run.");
        assert_eq!(line(&[notice(Kind::Crew, "Dev", Reason::Waiting)]), "[Muya] Crew run 00ab of \"Dev\" needs an answer. Read it with read_crew_run.");
        let many = |n: usize| line(&(0..n).map(|i| notice(Kind::Agent, &format!("a{i}"), Reason::Finished)).collect::<Vec<_>>());
        assert_eq!(many(2), "[Muya] \"a0\" and \"a1\" have stopped or need attention. Read them with read_background_agents or read_crew_run.");
        assert!(many(5).starts_with("[Muya] \"a0\", \"a1\", \"a2\", \"a3\" and \"a4\" have"), "{}", many(5));
        assert!(many(8).starts_with("[Muya] \"a0\", \"a1\", \"a2\", \"a3\", \"a4\" and 3 more have"), "{}", many(8));
    }

    #[test]
    fn the_same_owner_needs_the_tab_and_the_process_or_the_conversation() {
        let was = OwnerTab { tab: "t".into(), program: "codex".into(), pid: 50, started: 9, conversation: "c".into() };
        let now = |f: fn(&mut OwnerTab)| {
            let mut n = was.clone();
            f(&mut n);
            was.is(&n)
        };
        assert!(now(|_| ()));
        assert!(now(|n| (n.pid, n.started) = (70, 20)), "resumed");
        assert!(now(|n| n.conversation.clear()), "the same process");
        assert!(!now(|n| n.conversation = "d".into()), "a new conversation in the same process");
        assert!(!now(|n| n.tab = "u".into()), "another tab with the same conversation");
        assert!(!now(|n| n.program = "opencode".into()));
        assert!(!now(|n| (n.conversation, n.pid) = (String::new(), 51)));
        assert!(!now(|n| (n.conversation, n.started) = (String::new(), 10)), "a reused pid");
        assert!(!OwnerTab::default().is(&OwnerTab::default()));
    }

    #[test]
    fn a_later_notice_is_another_one() {
        let first = Due::new(Reason::Waiting, None);
        let later = Due::new(Reason::Finished, Some(&Due { since_ms: u64::MAX - 1, ..first.clone() }));
        assert_eq!(later.since_ms, u64::MAX);
        let mut due = Some(later);
        assert!(!Change::Ended.on(&mut due, first.since_ms));
        assert!(due.is_some());
        assert!(Change::Ended.on(&mut due, u64::MAX) && due.is_none());
    }
}

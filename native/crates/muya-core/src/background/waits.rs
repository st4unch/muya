//! Calls of background agents that wait for the operator (docs/prd-agent-reach.md §5.3, §5.6). One held call has
//! one owner, the broker future that made it: its state goes once from held to sent, cancelled or expired, by one
//! compare-and-set. Nothing of a call is kept here but whose it is and how long it has waited, and nothing goes on disk.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::time::Instant;

pub const LIMIT: Duration = Duration::from_secs(50 * 60);
/// Calls that wait at the same time, of one agent and of all. One more is answered at once that the store is locked.
const MOST_OF_ONE: usize = 8;
const MOST: usize = 64;
pub const STAYED_LOCKED: &str = "The Password Store stayed locked for 50 minutes";
pub const NOT_ANSWERED: &str = "The operator did not answer the tool request within 50 minutes.";
/// Told once for all waiting agents, and again only after an unlock. The payload is `{"agents": n}`.
pub const EVENT: &str = "muya://agents-wait-for-store";

const HELD: u8 = 0;
const SENT: u8 = 1;
const CANCELLED: u8 = 2;
const EXPIRED: u8 = 3;

/// Why a call was refused before anything of it was sent, so that it may be made once more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    Locked,
}

tokio::task_local! {
    static REFUSED: Arc<AtomicBool>;
    static GONE: Arc<AtomicBool>;
}

/// Said at the places where the store is asked and nothing was sent yet, beside the text that goes to the caller.
pub(crate) fn refuse(_: Refused) {
    let _ = REFUSED.try_with(|r| r.store(true, Ordering::SeqCst));
}

/// One try of a call, and whether it was refused in a way that may be repeated.
pub(crate) async fn attempt<F: std::future::Future>(call: F) -> (F::Output, Option<Refused>) {
    let flag = Arc::new(AtomicBool::new(false));
    let out = REFUSED.scope(flag.clone(), call).await;
    (out, flag.load(Ordering::SeqCst).then_some(Refused::Locked))
}

/// Runs `call` so that it can see that whoever asked has gone; `hung_up` ends when that happens.
pub(crate) async fn with_caller<F: std::future::Future>(call: F, hung_up: impl std::future::Future<Output = ()>) -> F::Output {
    let gone = Arc::new(AtomicBool::new(false));
    let call = GONE.scope(gone.clone(), call);
    tokio::pin!(call);
    tokio::select! {
        biased;
        out = &mut call => return out,
        _ = hung_up => gone.store(true, Ordering::SeqCst),
    }
    call.await
}

pub(crate) fn caller_gone() -> bool {
    GONE.try_with(|g| g.load(Ordering::SeqCst)).unwrap_or(false)
}

struct Wait {
    agent: String,
    since_ms: u64,
    until: Instant,
    state: AtomicU8,
    tools: bool,
}

/// The waits of all agents. A clone is the same list.
#[derive(Clone, Default)]
pub(crate) struct Waits(Arc<Inner>);

#[derive(Default)]
struct Inner {
    held: Mutex<Vec<Arc<Wait>>>,
    /// Why a wait expired and an agent or crew item could not continue.
    gave_up: Mutex<HashMap<String, &'static str>>,
    told: AtomicBool,
    /// 0 = [`LIMIT`]. Tests shorten it.
    limit_ms: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a view shows: the oldest wait and how many are behind it.
pub(crate) struct Shown {
    pub since_ms: u64,
    pub more: usize,
    pub tools: bool,
}

/// The owner's end of a wait. Dropping it cancels the wait.
pub(crate) struct Held {
    waits: Waits,
    wait: Arc<Wait>,
}

impl Waits {
    /// `before`: the wait this one goes on from, when the repeated call was refused again: same limit, same start.
    pub fn hold(&self, agent: &str, before: Option<&Held>) -> Option<Held> {
        {
            let held = lock(&self.0.held);
            if held.len() >= MOST || held.iter().filter(|w| w.agent == agent).count() >= MOST_OF_ONE {
                return None;
            }
        }
        Some(self.hold_kind(agent, before, false))
    }

    /// A question of an agent for tools; it has at most one.
    pub fn hold_tools(&self, agent: &str) -> Held {
        self.hold_kind(agent, None, true)
    }

    fn hold_kind(&self, agent: &str, before: Option<&Held>, tools: bool) -> Held {
        let limit = Some(self.0.limit_ms.load(Ordering::Relaxed)).filter(|ms| *ms > 0).map_or(LIMIT, Duration::from_millis);
        let (since_ms, until) = before.map_or_else(|| (super::manager::now_ms(), Instant::now() + limit), |b| (b.wait.since_ms, b.wait.until));
        let wait = Arc::new(Wait { agent: agent.into(), since_ms, until, tools, state: AtomicU8::new(HELD) });
        lock(&self.0.held).push(wait.clone());
        Held { waits: self.clone(), wait }
    }

    pub fn cancel(&self, agent: &str) {
        lock(&self.0.held).retain(|w| w.agent != agent || w.state.compare_exchange(HELD, CANCELLED, Ordering::SeqCst, Ordering::SeqCst).is_err());
    }

    pub fn shown(&self, agent: &str) -> Option<Shown> {
        let held = lock(&self.0.held);
        let mine = held.iter().filter(|w| w.agent == agent);
        let more = mine.clone().count().checked_sub(1)?;
        let w = mine.min_by_key(|w| w.since_ms)?;
        Some(Shown { since_ms: w.since_ms, more, tools: w.tools })
    }

    pub fn agents(&self) -> HashSet<String> {
        lock(&self.0.held).iter().map(|w| w.agent.clone()).collect()
    }

    pub fn store_count(&self) -> usize {
        lock(&self.0.held).iter().filter(|w| !w.tools).map(|w| &w.agent).collect::<HashSet<_>>().len()
    }

    /// Whether this is the first one to tell the operator since the last unlock.
    pub fn tell(&self) -> bool {
        !self.0.told.swap(true, Ordering::SeqCst)
    }

    pub fn unlocked(&self) {
        self.0.told.store(false, Ordering::SeqCst);
    }

    pub fn give_up(&self, agent: &str, reason: &'static str) {
        lock(&self.0.gave_up).insert(agent.into(), reason);
    }

    pub fn gave_up(&self, agent: &str) -> Option<&'static str> {
        lock(&self.0.gave_up).get(agent).copied()
    }

    /// The agent was given something new to do.
    pub fn begin(&self, agent: &str) {
        lock(&self.0.gave_up).remove(agent);
    }

    pub fn set_limit(&self, limit: Duration) {
        self.0.limit_ms.store(limit.as_millis().max(1) as u64, Ordering::Relaxed);
    }
}

impl Held {
    fn finish(&self, state: u8) -> bool {
        let won = self.wait.state.compare_exchange(HELD, state, Ordering::SeqCst, Ordering::SeqCst).is_ok();
        lock(&self.waits.0.held).retain(|w| !Arc::ptr_eq(w, &self.wait));
        won
    }

    pub fn is_held(&self) -> bool {
        self.wait.state.load(Ordering::SeqCst) == HELD
    }

    pub fn over(&self) -> bool {
        Instant::now() >= self.wait.until
    }

    /// The call may be made once more. False when it was stopped or its time is over.
    pub fn send(&self) -> bool {
        !self.over() && self.finish(SENT)
    }

    /// An answer whose deadline was already checked when it was accepted.
    pub fn answered(&self) -> bool {
        self.finish(SENT)
    }

    /// True for the one who has to say that the time is over.
    pub fn expire(&self) -> bool {
        self.finish(EXPIRED)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.finish(CANCELLED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn held_call_has_one_terminal_transition() {
        let waits = Waits::default();
        let call = waits.hold("agent", None).unwrap();
        assert_eq!(waits.shown("agent").unwrap().more, 0);
        waits.cancel("agent");
        assert!(!call.send() && !call.is_held());
        assert!(waits.shown("agent").is_none());

        let call = waits.hold("agent", None).unwrap();
        assert!(call.send());
        assert!(!call.send() && !call.expire(), "sent once, and nothing after it");

        let call = waits.hold("agent", None).unwrap();
        tokio::time::advance(LIMIT).await;
        assert!(!call.send(), "an unlock at the limit is too late");
        assert!(call.expire() && !call.expire());
    }

    #[tokio::test(start_paused = true)]
    async fn a_wait_that_goes_on_keeps_its_limit_and_the_operator_is_told_once() {
        let waits = Waits::default();
        let first = waits.hold("a", None).unwrap();
        let (second, other) = (waits.hold("a", None).unwrap(), waits.hold("b", None).unwrap());
        assert_eq!(waits.shown("a").unwrap().more, 1);
        assert_eq!(waits.agents().len(), 2);
        assert!(waits.tell() && !waits.tell());
        waits.unlocked();
        assert!(waits.tell());

        tokio::time::advance(LIMIT - Duration::from_secs(1)).await;
        assert!(first.send());
        let again = waits.hold("a", Some(&first)).unwrap();
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(again.over());
        drop((second, other, again));
        assert!(waits.agents().is_empty(), "a dropped call is not waiting");
    }

    #[tokio::test]
    async fn only_a_marked_refusal_may_be_repeated_and_a_caller_that_goes_is_seen() {
        assert_eq!(attempt(async { 1 }).await, (1, None));
        assert_eq!(attempt(async { refuse(Refused::Locked) }).await.1, Some(Refused::Locked));
        assert!(!with_caller(async { caller_gone() }, std::future::pending()).await);
        let seen = with_caller(async {
            tokio::task::yield_now().await;
            caller_gone()
        }, std::future::ready(()));
        assert!(seen.await);
    }

    #[tokio::test]
    async fn an_agent_cannot_fill_the_list() {
        let waits = Waits::default();
        let mine: Vec<_> = (0..MOST_OF_ONE).map(|_| waits.hold("a", None).unwrap()).collect();
        assert!(waits.hold("a", None).is_none());
        assert!(waits.hold("b", None).is_some(), "another one still waits");
        drop(mine);
        assert!(waits.hold("a", None).is_some());
        let all: Vec<_> = (0..MOST).map(|n| waits.hold(&format!("n{n}"), None).unwrap()).collect();
        assert!(waits.hold("late", None).is_none());
        drop(all);
    }
}

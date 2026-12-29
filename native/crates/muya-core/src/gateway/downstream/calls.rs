//! Calls that take longer than a client waits. Codex gives a tool 60 s, so after 50 s the caller gets an id
//! instead of the result; the call goes on, and `run_tool` with that id waits for it. The id is random and
//! belongs to the session that made the call.

use super::process::Audited;
use super::*;
use std::sync::atomic::Ordering;
use tokio::sync::watch;

pub(super) const REPLY_WAIT: Duration = Duration::from_secs(50);
/// For a call whose approval or start already took the client's time.
const LEAST_WAIT: Duration = Duration::from_secs(2);
/// The longest that one call may take.
pub(super) const CALL_LIMIT: Duration = Duration::from_secs(30 * 60);
/// How long a result can be asked for, from the start of its call.
const KEEP: Duration = Duration::from_secs(60 * 60);
const MOST: usize = 32;
pub(super) const PREFIX: &str = "muya-call.";
/// The session name of the MCP page's own test of a tool. Nobody would come back for its result.
pub(super) const APP: &str = "muya-app";

type Outcome = watch::Receiver<Option<Result<Value>>>;

pub(super) struct Call {
    session: String,
    tool: String,
    canonical: Option<String>,
    started: Instant,
    outcome: Outcome,
}

async fn within(outcome: &mut Outcome, wait: Duration) -> Option<Result<Value>> {
    match tokio::time::timeout(wait, outcome.wait_for(Option::is_some)).await {
        Ok(Ok(done)) => done.clone(),
        Ok(Err(_)) => Some(Err(Failure::unavailable("The tool call was lost."))),
        Err(_) => None,
    }
}

fn running(id: &str, tool: &str) -> Value {
    let text = format!(
        "{tool} is still running. This is not its result. To wait for the result, call run_tool with id \"{PREFIX}{id}\" and no \
         arguments, again if needed. Do not start the tool a second time."
    );
    json!({"content": [{"type": "text", "text": text}], "isError": false})
}

impl Gateway {
    /// How long a call waits for its result before the caller gets an id. Tests shorten it.
    pub fn set_reply_wait(&self, wait: Duration) {
        self.reply_ms.store(wait.as_millis().max(1) as u64, Ordering::Relaxed);
    }

    fn reply_wait(&self) -> Duration {
        Duration::from_millis(self.reply_ms.load(Ordering::Relaxed))
    }

    /// Run `work` to its end, whoever still waits for it. `since` is when the caller asked.
    pub(super) async fn follow(
        &self,
        work: impl std::future::Future<Output = Result<Value>> + Send + 'static,
        session: &str,
        tool: &str,
        canonical: Option<String>,
        since: Instant,
    ) -> Result<Value> {
        let (done, mut outcome) = watch::channel(None);
        let task = tokio::spawn(async move {
            let _ = done.send(Some(work.await));
        });
        let all = self.reply_wait();
        let wait = if session == APP { all } else { all.saturating_sub(since.elapsed()).max(LEAST_WAIT.min(all)) };
        if let Some(result) = within(&mut outcome, wait).await {
            return result;
        }
        let mut state = self.state.lock().unwrap();
        state.calls.retain(|_, c| c.started.elapsed() < KEEP);
        if session == APP || state.calls.len() >= MOST {
            task.abort();
            return Err(Failure::new("timeout", "The tool call timed out."));
        }
        let id = format!("{:032x}", rand::random::<u128>());
        let reply = running(&id, tool);
        state.calls.insert(id, Call { session: session.into(), tool: tool.into(), canonical, started: since, outcome });
        Ok(reply)
    }

    /// The answer to an id that `follow` gave out; `None` for any other id.
    pub(super) async fn followed(&self, id: &str, session: &str, access: &(impl VaultAccess + ?Sized)) -> Option<Audited> {
        let id = id.strip_prefix(PREFIX)?;
        let known = self
            .state
            .lock()
            .unwrap()
            .calls
            .get(id)
            .filter(|c| c.session == session && c.started.elapsed() < KEEP)
            .map(|c| (c.tool.clone(), c.canonical.clone(), c.outcome.clone()));
        let Some((tool, canonical, mut outcome)) = known else {
            let error = Failure::new("not_found", "There is no such call. Results are kept for one hour, for the session that made the call.");
            return Some(Audited { result: Err(error), canonical: None, decision: "allow", id: None });
        };
        let result = match within(&mut outcome, self.reply_wait()).await {
            // A secret that was stored since the call started is hidden too.
            Some(result) => result.and_then(|value| bounded_result(value, &access.redactions())),
            None => Ok(running(id, &tool)),
        };
        Some(Audited { result, canonical, decision: "allow", id: Some(tool) })
    }
}

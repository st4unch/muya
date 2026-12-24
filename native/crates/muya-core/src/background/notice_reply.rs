//! The second place where the broker tells an owner: beside the reply to its next request, and what a written reply settles.

use super::notice::Attached;
use crate::broker::{bind_by_ancestry, blocking, verified_caller, BrokerHost};
use serde_json::{json, Value};

/// What is to be settled once it is known whether the reply went out.
#[derive(Default)]
pub(crate) struct After {
    attached: Option<Attached>,
    /// The agent, or the run, whose state the reply holds.
    agent: Option<String>,
    run: Option<String>,
}

/// Adds the field `notice` to `resp` if something is due for the caller, which must have asked for it. Otherwise `resp` stays as it is.
pub(crate) async fn add<H: BrokerHost>(host: &H, line: &str, pid: Option<i32>, resp: &mut String) -> After {
    let mut after = After::default();
    // Most requests have neither, and are not looked into.
    let (asks, reads) = (line.contains("\"notices\""), line.contains("read_"));
    if !(asks && host.has_notices()) && !reads {
        return after;
    }
    let Ok(req) = serde_json::from_str::<Value>(line) else { return after };
    let named = |k: &str| req[k].as_str().is_some_and(|t| !t.trim().is_empty());
    let id = |path: &str| serde_json::from_str::<Value>(resp).ok()?.pointer(path)?.as_str().map(str::to_string);
    match req["op"].as_str() {
        Some("read_background_agents") if named("target") => after.agent = id("/agent/id"),
        Some("read_crew_run") if named("run") => after.run = id("/run/id"),
        _ => {}
    }
    if req["notices"] != 1 || !host.has_notices() {
        return after;
    }
    let Some(pid) = pid.filter(|p| *p > 1) else { return after };
    if host.background().is_some_and(|m| blocking(|| m.guest(pid)).is_some()) {
        return after;
    }
    let mut caller = verified_caller(Some(pid));
    if caller.is_empty() {
        caller = bind_by_ancestry(host, pid).await;
    }
    if caller.is_empty() {
        return after;
    }
    let Some(tab) = blocking(|| host.caller_tab(pid, &caller)) else { return after };
    let Some(end) = resp.rfind('}').filter(|i| *i > 1) else { return after };
    if let Some(a) = host.take_notice(&tab) {
        // Put in as text: the rest of the reply keeps its bytes.
        resp.insert_str(end, &format!(",\"notice\":{}", json!(a.text)));
        after.attached = Some(a);
    }
    after
}

impl After {
    pub(crate) fn written<H: BrokerHost>(self, host: &H, ok: bool) {
        if let (Some(id), Some(m)) = (self.agent, host.background()) {
            blocking(|| m.answered(&id, ok));
        }
        if let (Some(id), Some(c)) = (self.run, host.crews()) {
            blocking(|| c.answered(&id, ok));
        }
        if let Some(a) = self.attached {
            blocking(|| host.notice_written(a, ok));
        }
    }
}

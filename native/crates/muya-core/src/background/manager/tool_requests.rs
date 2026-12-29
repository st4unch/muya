//! An approval belongs to one engine turn. Restart tickets survive that engine, but not Stop or Close.
use super::*;
use crate::background::tools::{self, Guest};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicUsize, Ordering};

const MAX_ASKS: u8 = 3;
const POLL: Duration = Duration::from_millis(50);
const DRAIN: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 60 });
/// Whatever still runs then, the restart ends: a call that an agent keeps open must not hold its place for ever.
const LATEST: Duration = Duration::from_secs(if cfg!(test) { 4 } else { 600 });
const ATTACHED: &str = "Attached. Muya restarts you with these tools; end your turn.";

pub(super) fn zero(n: &u8) -> bool {
    *n == 0
}

/// What was asked and refused in this run by the same member: a new try has a new agent, not new requests.
pub(super) fn asked_before(records: &[Record], seat: Option<&Seat>, role: &str) -> (u8, Vec<String>) {
    let Some(seat) = seat else { return Default::default() };
    let same = records.iter().filter(|r| r.role == role && r.seat.as_ref().is_some_and(|s| s.run == seat.run && s.text == seat.text));
    same.fold(Default::default(), |(asks, mut refused): (u8, Vec<String>), r| {
        refused.extend(r.refused_groups.iter().cloned());
        (asks.max(r.tool_asks), refused)
    })
}

impl Record {
    pub(super) fn check_request(&self, group: &str) -> Result<&'static str, String> {
        let (_, scope) = tools::REQUEST_GROUPS
            .iter()
            .find(|(g, _)| *g == group)
            .ok_or("Name one tool group: ssh, secrets, mcp, skills, sessions, operations, or schedules.")?;
        if self.refused_groups.iter().any(|g| g == group) {
            return Err("The operator already refused this group for this agent.".into());
        }
        if self.limited {
            tools::beside_list(&[group.into()])?;
        }
        if self.tool_asks >= MAX_ASKS {
            return Err("This agent has already made three tool requests.".into());
        }
        if tools::request_scope(group, self.files, self.limited).is_empty() {
            return Err("No tool in this group can be attached to this agent.".into());
        }
        Ok(scope)
    }

    pub(super) fn default_request(&self, defaults: &[String], group: &str) -> bool {
        let defaults = self.seat.as_ref().and_then(|s| s.tool_defaults.as_deref()).unwrap_or(defaults);
        matches!(group, "mcp" | "skills")
            && !self.no_tools
            && !self.limited
            && !self.seat.as_ref().is_some_and(|s| s.limited)
            && defaults.iter().any(|d| d == group)
    }

    pub(super) fn grant_request(&mut self, group: &str, by_default: bool) {
        // Save the actual names: an older Muya must not interpret a restricted grant as a whole group.
        for n in tools::request_scope(group, self.files, self.limited) {
            if !self.tools.iter().any(|t| t == n) {
                self.tools.push(n.into());
                if by_default {
                    self.by_default.push(n.into());
                }
            }
        }
        self.requested_groups.push(group.into());
    }

    /// For people: a group that was asked for by its name, instead of each of its tools.
    pub(super) fn shown_tools(&self) -> Vec<String> {
        let of = |t: &str| self.requested_groups.iter().find(|g| tools::request_scope(g, self.files, self.limited).contains(&t));
        let mut out: Vec<String> = vec![];
        for t in &self.tools {
            let name = of(t).unwrap_or(t);
            if !out.contains(name) {
                out.push(name.clone());
            }
        }
        out
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Shown {
    id: String,
    agent_id: String,
    agent_name: String,
    group: String,
    reason: String,
    scope: &'static str,
}

#[derive(Serialize)]
pub(super) struct Card {
    #[serde(flatten)]
    shown: Shown,
    hash: String,
}

pub(super) struct Pending {
    pub card: Card,
    hold: Held,
    pid: i32,
    turn: u64,
    decision: Option<bool>,
    auto: bool,
}

impl Pending {
    pub fn open(&self) -> bool {
        self.decision.is_none() && self.hold.is_held() && !self.hold.over()
    }
}

pub(super) struct Restart {
    pub id: String,
    pid: i32,
    group: String,
    approved: Instant,
    delivered: Option<Instant>,
    stopping: Option<Instant>,
}

/// Tracks a broker call through its reply, not just through dispatch to the underlying tool.
pub(crate) struct ToolCall(Arc<AtomicUsize>);

impl Drop for ToolCall {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The held future is its own cleanup owner if the dispatch is cancelled.
struct Asking<'a> {
    m: &'a Manager,
    agent: &'a str,
    id: String,
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        let mut g = self.m.lock();
        if g.tool_requests.get(self.agent).is_some_and(|p| p.card.shown.id == self.id) {
            g.tool_requests.remove(self.agent);
            drop(g);
            (self.m.changed)();
        }
    }
}

fn fail(code: &str, reason: impl AsRef<str>) -> Value {
    json!({"ok": false, "code": code, "error": reason.as_ref()})
}

impl Manager {
    pub(crate) fn track_tool_call(&self, guest: &Guest) -> Result<Option<ToolCall>, String> {
        if guest.id.is_empty() {
            return Ok(None);
        }
        let g = self.lock();
        let run = g.running.get(&guest.id).filter(|r| r.worker.pid() == guest.pid && !r.worker.is_ending());
        if let Some(run) = run.filter(|_| !g.restarts.get(&guest.id).is_some_and(|r| r.stopping.is_some())) {
            run.calls.fetch_add(1, Ordering::Relaxed);
            Ok(Some(ToolCall(run.calls.clone())))
        } else {
            Err("This background agent's turn is ending.".into())
        }
    }

    fn begin_request<'a>(&'a self, guest: &'a Guest, group: &str, reason: String) -> Result<Asking<'a>, String> {
        let defaults = self.providers().and_then(|p| p.default_tools()).unwrap_or_default();
        let id = {
            let mut g = self.lock();
            let r = g.records.iter().find(|r| r.id == guest.id).ok_or("The agent is no longer running.")?;
            let run = g
                .running
                .get(&guest.id)
                .filter(|run| {
                    run.worker.pid() == guest.pid
                        && !run.worker.is_ending()
                        && run.failed.is_none()
                        && matches!(run.worker.snapshot().state, State::Working | State::Waiting)
                })
                .filter(|_| !r.halted)
                .ok_or("The agent's turn ended.")?;
            if g.tool_requests.contains_key(&guest.id) || g.restarts.contains_key(&guest.id) {
                return Err("There is already a tool request or restart for this agent.".into());
            }
            let mut scope = r.check_request(group)?;
            let effective = tools::names(&r.tools, r.files);
            if tools::request_scope(group, r.files, r.limited).iter().all(|n| effective.contains(n)) {
                return Err("This group is already attached.".into());
            }
            if r.files == Files::Read {
                scope = match group {
                    "mcp" => "Search connected MCP servers and call only tools declared read-only.",
                    "skills" => scope,
                    _ => "Use only the read-only tools of this group.",
                };
            } else if group == "ssh" && r.limited {
                scope = "Use configured SSH servers with only the Password Store entries handed to this agent.";
            }
            let auto = r.default_request(&defaults, group);
            let id = new_id();
            let shown = Shown {
                id: id.clone(),
                agent_id: guest.id.clone(),
                agent_name: super::super::shown(&r.name, 64),
                group: group.into(),
                reason,
                scope,
            };
            let hash = Sha256::digest(serde_json::to_vec(&shown).map_err(|e| e.to_string())?).iter().map(|b| format!("{b:02x}")).collect();
            let (pid, turn) = (run.worker.pid(), run.turn);
            let at = g.records.iter().position(|r| r.id == guest.id).unwrap();
            g.records[at].tool_asks += 1;
            if let Err(e) = self.save(&g) {
                g.records[at].tool_asks -= 1;
                return Err(e);
            }
            g.tool_requests.insert(
                guest.id.clone(),
                Pending { card: Card { shown, hash }, hold: self.waits.hold_tools(&guest.id), pid, turn, decision: auto.then_some(true), auto },
            );
            id
        };
        (self.changed)();
        Ok(Asking { m: self, agent: &guest.id, id })
    }

    /// Only the app RPC can decide. Its answer must match the exact card, and only counts once.
    pub fn decide_tools(&self, agent: &str, group: &str, id: &str, hash: &str, allow: bool) -> Result<(), String> {
        {
            let mut g = self.lock();
            let p = g.tool_requests.get(agent).filter(|p| p.open()).ok_or("This tool request is no longer open.")?;
            if (group, id, hash) != (&p.card.shown.group, &p.card.shown.id, &p.card.hash) {
                return Err("This answer does not match the tool request shown.".into());
            }
            if !g.running.get(agent).is_some_and(|r| {
                r.worker.pid() == p.pid
                    && r.turn == p.turn
                    && !r.worker.is_ending()
                    && matches!(r.worker.snapshot().state, State::Working | State::Waiting)
            }) {
                return Err("The agent's turn ended.".into());
            }
            if !allow {
                let at = g.records.iter().position(|r| r.id == agent).ok_or("That agent no longer exists.")?;
                g.records[at].refused_groups.push(group.into());
                if let Err(e) = self.save(&g) {
                    g.records[at].refused_groups.pop();
                    return Err(e);
                }
            }
            g.tool_requests.get_mut(agent).unwrap().decision = Some(allow);
        }
        (self.changed)();
        Ok(())
    }

    pub(crate) async fn request_tools(&self, guest: &Guest, group: &str, reason: String) -> Value {
        let asking = match self.begin_request(guest, group, reason) {
            Ok(a) => a,
            Err(e) => return fail("not_available", e),
        };
        loop {
            // First the answer: the operator was told that it counts.
            if let Some(result) = self.take_decision(&asking) {
                if result["ok"] == true {
                    if let Some(m) = self.me.upgrade() {
                        let (agent, id) = (guest.id.clone(), asking.id.clone());
                        tokio::spawn(async move { m.restart_with_tools(&agent, &id).await });
                    }
                }
                (self.changed)();
                return result;
            }
            if waits::caller_gone() {
                return fail("cancelled", "Whoever asked has gone away.");
            }
            tokio::time::sleep(POLL).await;
        }
    }

    fn take_decision(&self, asking: &Asking<'_>) -> Option<Value> {
        let mut g = self.lock();
        let agent = asking.agent;
        let Some(p) = g.tool_requests.get(agent).filter(|p| p.card.shown.id == asking.id) else {
            return Some(fail("cancelled", "The agent's turn ended."));
        };
        if !p.hold.is_held()
            || !g.running.get(agent).is_some_and(|r| {
                r.worker.pid() == p.pid
                    && r.turn == p.turn
                    && !r.worker.is_ending()
                    && matches!(r.worker.snapshot().state, State::Working | State::Waiting)
            })
        {
            return Some(fail("cancelled", "The agent's turn ended."));
        }
        let Some(allow) = p.decision else {
            return p.hold.over().then(|| {
                if p.hold.expire() && g.records.iter().any(|r| r.id == agent && r.seat.is_some()) {
                    self.waits.give_up(agent, waits::NOT_ANSWERED);
                }
                fail("not_answered", waits::NOT_ANSWERED)
            });
        };
        if !p.hold.answered() {
            return Some(fail("cancelled", "The tool request is no longer open."));
        }
        if !allow {
            return Some(fail("refused", "The operator refused this tool group."));
        }
        let p = g.tool_requests.remove(agent).unwrap();
        let group = p.card.shown.group;
        let at = g.records.iter().position(|r| r.id == agent).unwrap();
        let old = g.records[at].clone();
        g.records[at].grant_request(&group, p.auto);
        g.records[at].state = State::Working;
        if let Err(e) = self.save(&g) {
            g.records[at] = old;
            return Some(fail("not_saved", e));
        }
        g.restarts.insert(
            agent.into(),
            Restart { id: asking.id.clone(), pid: p.pid, group, approved: Instant::now(), delivered: None, stopping: None },
        );
        Some(json!({ "ok": true, "message": ATTACHED, "restartId": asking.id }))
    }

    /// The sidecar sent the answer to the engine. Until then, interrupting the turn could eat its tool result.
    pub(crate) fn tools_delivered(&self, guest: &Guest, id: &str) {
        if let Some(r) = self.lock().restarts.get_mut(&guest.id).filter(|r| r.id == id && r.pid == guest.pid) {
            r.delivered.get_or_insert_with(Instant::now);
        }
    }

    async fn restart_with_tools(&self, agent: &str, id: &str) {
        let (text, stop_error) = loop {
            {
                let mut g = self.lock();
                let g = &mut *g;
                let Some(r) = g.restarts.get_mut(agent).filter(|r| r.id == id) else {
                    return;
                };
                if g.records.iter().any(|r| r.id == agent && r.state == State::Failed) {
                    g.restarts.remove(agent);
                    return;
                }
                match g.running.get_mut(agent) {
                    None => break (format!("The tools {} are attached now. Go on with your task.", r.group), None),
                    Some(run) => {
                        let snap = run.worker.snapshot();
                        let resume = || format!("The tools {} are attached now. Go on with your task.", r.group);
                        let calls = run.calls.load(Ordering::Relaxed);
                        let late = r.approved.elapsed() >= LATEST;
                        // Its turn is over: nobody takes the result of a call that still runs.
                        if snap.state == State::Idle && snap.unread == 0 && (calls == 0 || r.approved.elapsed() >= DRAIN) {
                            r.stopping.get_or_insert_with(Instant::now);
                            run.close();
                            break (resume(), snap.error);
                        }
                        if r.stopping.is_none()
                            && !run.worker.is_ending()
                            && (late || (snap.unread == 0 && calls == 0 && r.delivered.is_some_and(|t| t.elapsed() < DRAIN)))
                        {
                            r.stopping = Some(Instant::now());
                            if let Err(e) = run.worker.stop() {
                                run.close();
                                break (String::new(), Some(e));
                            }
                        }
                        // After sixty seconds with sibling calls (or queued input), let the turn end naturally.
                        // If we did interrupt, only close once the engine can save the turn, or reports no end.
                        if r.stopping.is_some_and(|t| t.elapsed() >= DRAIN) {
                            run.close();
                            break (String::new(), Some("The engine did not finish its interrupted turn.".into()));
                        }
                        if r.delivered.is_none() && r.approved.elapsed() >= DRAIN && calls == 0 {
                            run.close();
                            break (String::new(), Some("The engine did not receive the tool request answer.".into()));
                        }
                    }
                }
            }
            tokio::time::sleep(POLL).await;
        };
        let Some(m) = self.me.upgrade() else { return };
        let (agent, id) = (agent.to_string(), id.to_string());
        let _ = tokio::task::spawn_blocking(move || {
            if let Err(e) = stop_error.map_or_else(|| m.send_inner(Who::Operator, &agent, &text, Some(&id)), Err) {
                m.restart_failed(&agent, &id, e);
            }
        })
        .await;
    }

    fn restart_failed(&self, agent: &str, id: &str, error: String) {
        let mut g = self.lock();
        if g.restarts.get(agent).is_none_or(|r| r.id != id) {
            return;
        }
        g.restarts.remove(agent);
        if let Some(run) = g.running.get_mut(agent) {
            run.close();
            run.restart_error = Some(error.clone());
        }
        let mut ring = false;
        if let Some(r) = g.records.iter_mut().find(|r| r.id == agent) {
            r.state = State::Closed;
            r.error = Some(error);
            if r.notify && !r.halted {
                r.notice_due = Some(Due::new(Reason::Failed, r.notice_due.as_ref()));
                ring = true;
            }
        }
        let _ = self.save(&g);
        drop(g);
        if ring {
            self.bell.ring();
        }
        (self.changed)();
    }
}

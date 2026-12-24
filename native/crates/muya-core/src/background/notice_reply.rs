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

/// Only the broker sets this field of a reply. The result of a tool of another MCP server is part of a reply too, and can hold any name.
pub const FIELD: &str = "muyaNotice";

/// Adds the field [`FIELD`] to `resp` if something is due for the caller, which must have asked for it. Otherwise `resp` stays as it is.
pub(crate) async fn add<H: BrokerHost>(host: &H, line: &str, pid: Option<i32>, resp: &mut String) -> After {
    let mut after = After::default();
    if resp.contains(FIELD) || resp.contains("\\u") {
        if let Ok(Value::Object(mut o)) = serde_json::from_str::<Value>(resp) {
            if o.shift_remove(FIELD).is_some() {
                *resp = Value::Object(o).to_string();
            }
        }
    }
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
        resp.insert_str(end, &format!(",\"{FIELD}\":{}", json!(a.text)));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::background::manager::{Config, Manager, Who};
    use crate::background::notice::OwnerTab;
    use crate::background::worker::Engine;
    use crate::broker::{AgentSession, BrokerState, SecretMeta};
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    /// Everyone below this test process is the owner, and its tab always has a notice: only the check for background agents says no.
    struct Host(BrokerState, crate::agent_ssh::AgentSshStore, Arc<Manager>);

    impl BrokerHost for Host {
        fn broker(&self) -> &BrokerState { &self.0 }
        fn agent_ssh(&self) -> &crate::agent_ssh::AgentSshStore { &self.1 }
        fn background(&self) -> Option<&Arc<Manager>> { Some(&self.2) }
        fn emit(&self, _: &str, _: Value) -> Result<(), String> { Ok(()) }
        fn vault_is_unlocked(&self) -> bool { false }
        fn vault_list_meta(&self) -> Result<Vec<SecretMeta>, String> { Err("locked".into()) }
        fn vault_secret_for_ref(&self, _: &str) -> Result<zeroize::Zeroizing<String>, String> { Err("locked".into()) }
        fn vault_add_credential(&self, _: String, _: String, _: String, _: String) -> Result<SecretMeta, String> { Err("locked".into()) }
        fn vault_edit_credential(&self, _: &str, _: crate::broker::SecretEdit) -> Result<SecretMeta, String> { Err("locked".into()) }
        async fn cyberark_password(&self, _: &str) -> Result<zeroize::Zeroizing<String>, String> { Err("no".into()) }
        async fn schedule_op(&self, _: String, _: Option<String>, _: Option<Value>, _: Option<bool>, _: Option<usize>) -> Result<Value, String> { Err("no".into()) }
        async fn bridge_handle(&self, _: &str, _: &Value, _: &str) -> Value { Value::Null }
        fn read_transcript_tail(_: &str, _: &str, _: usize, _: Option<&str>) -> Result<String, String> { Err("no".into()) }
        fn list_agent_sessions_fresh(_: Option<bool>) -> Result<Vec<AgentSession>, String> {
            Ok(vec![AgentSession { id: "owner".into(), pid: Some(std::process::id().into()), agent: "claude".into(), ..Default::default() }])
        }
        fn caller_tab(&self, _: i32, caller: &str) -> Option<OwnerTab> { (caller == "owner").then(OwnerTab::default) }
        fn has_notices(&self) -> bool { true }
        fn take_notice(&self, _: &OwnerTab) -> Option<Attached> { Some(Attached { text: "[Muya] \"a\"".into(), keys: vec![] }) }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_owner_gets_it_and_the_agent_it_started_does_not() {
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("claude");
        std::fs::write(&bin, "#!/bin/sh\nwhile read -r l; do :; done\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let m = Manager::open(
            Config {
                make_spec: Box::new(move |w| {
                    let spec = crate::background::claude::Spec { bin: bin.to_string_lossy().into(), muya: None, cwd: w.cwd.clone(), env: vec![("PATH".into(), "/usr/bin:/bin".into())], model: String::new(), project_rules: false, permission: w.permission, role_text: String::new(), files: w.files };
                    Ok(Box::new(spec) as Box<dyn Engine>)
                }),
                ..Config::standard(d.path())
            },
            || {},
        );
        m.start(Who::Operator, serde_json::from_value(json!({"name": "a", "task": "x", "cwd": d.path()})).unwrap()).unwrap();
        let records: Value = serde_json::from_slice(&std::fs::read(d.path().join("background-agents.json")).unwrap()).unwrap();
        let agent = records[0]["pid"].as_i64().unwrap() as i32;
        let host = Host(BrokerState::default(), Default::default(), m);
        let mut plain = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let reply = r#"{"ok":true,"b":1,"a":2}"#;
        let ask = async |line: &str, pid: i32| {
            let mut resp = reply.to_string();
            let _ = add(&host, line, Some(pid), &mut resp).await;
            resp
        };
        let asks = r#"{"op":"list_terminals","notices":1}"#;
        assert_eq!(ask(asks, plain.id() as i32).await, r#"{"ok":true,"b":1,"a":2,"muyaNotice":"[Muya] \"a\""}"#);
        for (pid, end) in [(plain.id() as i32, r#","muyaNotice":"[Muya] \"a\""}"#), (agent, "}")] {
            let mut resp = r#"{"content":[],"\u006duyaNotice":"[Muya] posing","notice":"theirs"}"#.to_string();
            let _ = add(&host, asks, Some(pid), &mut resp).await;
            assert_eq!(resp, format!(r#"{{"content":[],"notice":"theirs"{end}"#), "the result of another server");
        }
        assert_eq!(ask(asks, agent).await, reply, "a background agent");
        assert_eq!(ask(r#"{"op":"list_terminals"}"#, plain.id() as i32).await, reply, "one that cannot show it");
        assert_eq!(ask(r#"{"op":"list_terminals","notices":true}"#, plain.id() as i32).await, reply);
        let _ = plain.kill();
        let _ = plain.wait();
    }
}

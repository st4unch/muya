//! Muya's own tools for a background agent. It starts without any; whoever starts it can attach groups of them, at the start or
//! later. The broker checks every call against this, so the list the agent sees is not what protects.

use super::roles::Files;
use muya_tool_catalog::{ToolMeta, MUYA_TOOL_META, NATIVE_TOOL_META};
use serde_json::{json, Value};

/// What can be attached as a whole, with the words the app shows.
pub const GROUPS: [(&str, &str); 9] = [
    ("ssh", "SSH servers"),
    ("secrets", "Password Store"),
    ("mcp", "MCP servers"),
    ("skills", "Skills"),
    ("sessions", "Sessions and terminals"),
    ("operations", "Operations"),
    ("schedules", "Schedules"),
    ("bridge", "Other Macs"),
    ("misc", "Plan board and usage"),
];
/// The tools of the servers connected to Muya. Adding or removing a server has to be attached by its own name.
const MCP: [&str; 4] = ["mcp_list_servers", "search_tools", "describe_tool", "run_tool"];
/// Never attached by name. `model_provider_propose` comes with a list of handed Password Store entries.
pub const PROVIDER_TOOLS: [&str; 2] = ["model_provider_propose", "background_agent_models"];

/// What was said in other conversations is the operator's: it could go to any model a background agent runs on.
pub const HISTORY_TOOLS: [&str; 2] = ["search_history", "read_history"];

/// What an agent gets with a list of handed entries (docs/prd-autonomous-model-providers.md §7.6).
const LIST_TOOLS: [&str; 3] = ["http_request", "model_provider_propose", "list_secrets"];

/// What cannot stand beside such a list: a tool that acts through another session or another Mac could name any entry
/// there, and a changed server would get a stored credential.
fn closed_beside_list(name: &str) -> bool {
    if LIST_TOOLS.contains(&name) {
        return false;
    }
    // `ssh_open` signs in from the app, which knows nothing of the list; `ssh_run` and the SSH sessions keep to it.
    matches!(name, "add_secret" | "update_secret" | "ssh_open" | "ssh_add_server" | "ssh_update_server" | "mcp_add_server" | "mcp_update_server")
        || NATIVE_TOOL_META.iter().chain(MUYA_TOOL_META.iter()).any(|m| m.name == name && !m.read_only && matches!(m.group, "sessions" | "schedules" | "bridge"))
}

/// Refuses tools that would undo a list of handed entries.
pub fn beside_list(tools: &[String]) -> Result<(), String> {
    // As groups, `ssh` and `mcp` come without the tools that change a server.
    match tools.iter().find(|t| ["all", "secrets", "sessions", "schedules", "bridge"].contains(&t.as_str()) || closed_beside_list(t)) {
        Some(t) => Err(format!("\"{t}\" cannot be attached together with `secrets`: with it the agent could reach entries it was not given. Name single tools instead, such as run_with_secrets.")),
        None => Ok(()),
    }
}

fn known() -> impl Iterator<Item = &'static ToolMeta> {
    MUYA_TOOL_META.iter().chain(&NATIVE_TOOL_META).filter(|m| m.name != "muya_agent" && !super::manager::OPS.contains(&m.name) && !super::crew_run::OPS.contains(&m.name) && !PROVIDER_TOOLS.contains(&m.name) && !HISTORY_TOOLS.contains(&m.name))
}

fn group(id: &str) -> Vec<&'static str> {
    match id {
        "all" => known().map(|m| m.name).chain(MCP).collect(),
        "mcp" => MCP.to_vec(),
        _ => {
            let id = if id == "skills" { "resources" } else { id };
            known().filter(|m| m.group == id).map(|m| m.name).collect()
        }
    }
}

/// Whether an agent that must not change anything may use it. What a tool of another server does is judged at the call.
fn only_reads(name: &str) -> bool {
    MCP.contains(&name) || known().any(|m| m.name == name && m.read_only)
}

/// Puts what was asked for in order: groups and single tools, each once. Unknown ones are refused.
pub fn check(wanted: &[String], files: Files) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = vec![];
    for w in wanted {
        let w = match w.trim().trim_start_matches("muya.") {
            "resources" => "skills",
            w => w,
        };
        let is_group = w == "all" || GROUPS.iter().any(|(id, _)| *id == w);
        if !is_group && !MCP.contains(&w) && !known().any(|m| m.name == w) {
            let groups = GROUPS.map(|(id, _)| id).join(", ");
            return Err(format!("\"{w}\" cannot be attached. Use all, a group ({groups}) or the name of a Muya tool."));
        }
        if files == Files::Read && !(if is_group { group(w) } else { vec![w] }).into_iter().any(only_reads) {
            return Err(format!("This agent must not change anything, so \"{w}\" cannot be attached to it."));
        }
        if !out.iter().any(|o| o == w) {
            out.push(w.into());
        }
    }
    Ok(out)
}

/// The names of the tools behind what was attached.
pub fn names(given: &[String], files: Files) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = vec![];
    for g in given {
        let mut found = group(g);
        if found.is_empty() {
            found = known().map(|m| m.name).chain(MCP).filter(|n| n == g).collect();
        }
        for n in found {
            if !out.contains(&n) && (files != Files::Read || only_reads(n)) {
                out.push(n);
            }
        }
    }
    out
}

/// The tool a broker request belongs to.
fn tool_of(op: &str) -> &str {
    match op {
        "list_servers" => "ssh_list_servers",
        "open" => "ssh_open",
        "send" => "ssh_send",
        "run" => "ssh_run",
        "scp" => "ssh_scp",
        "session_open" => "ssh_session_open",
        "session_exec" => "ssh_session_exec",
        "session_close" => "ssh_session_close",
        "add_server" => "ssh_add_server",
        "update_server" => "ssh_update_server",
        "remove_server" => "ssh_remove_server",
        "list_psmp_profiles" => "ssh_list_psmp_profiles",
        "gw.mcp_add" => "mcp_add_server",
        "gw.mcp_update" => "mcp_update_server",
        "gw.mcp_list" => "mcp_list_servers",
        "gw.mcp_remove" => "mcp_remove_server",
        "gw.search" | "gw.rerank" => "search_tools",
        "gw.describe" | "gw.client_tools" => "describe_tool",
        "gw.run" | "gw.client_run" => "run_tool",
        op => op,
    }
}

/// A caller that turned out to be a background agent.
#[derive(Debug, Clone)]
pub struct Guest {
    pub id: String,
    pub pid: i32,
    pub cwd: String,
    pub files: Files,
    pub given: Vec<String>,
    /// Its name, for what the operator is shown.
    pub name: String,
    /// The session it works for; empty = the operator.
    pub owner: String,
    /// Whose list of handed entries counts (`handed`); None = it was started without `secrets`.
    pub list: Option<String>,
}

impl Guest {
    /// Who it is for everything that belongs to a session, such as the tabs it opened.
    pub fn caller(&self) -> String {
        format!("background:{}", self.id)
    }

    /// `reads`: whether a tool of a connected server only reads, for `gw.run`.
    pub fn allows(&self, op: &str, reads: impl FnOnce() -> bool) -> Result<(), String> {
        // Written for the log of calls, not a tool.
        if matches!(op, "gw.record" | "gw.hook_record") {
            return Ok(());
        }
        let tool = tool_of(op);
        if super::crew_run::OPS.contains(&tool) {
            return Err("FORBIDDEN: a background agent cannot use crews.".into());
        }
        if super::manager::OPS.contains(&tool) {
            return Err("FORBIDDEN: a background agent cannot use background agents.".into());
        }
        if tool == "background_agent_models" {
            return Err("FORBIDDEN: a background agent cannot list model providers.".into());
        }
        if tool == "model_provider_propose" && (self.list.is_none() || self.files == Files::Read) {
            return Err("FORBIDDEN: a background agent can add a model provider only when it was given a Password Store entry for it (`secrets`).".into());
        }
        if HISTORY_TOOLS.contains(&tool) {
            return Err("FORBIDDEN: a background agent cannot search or read past conversations. Whoever started you can put what you need into the task.".into());
        }
        if self.id.is_empty() {
            return Err("FORBIDDEN: this process was separated from what started it, so Muya cannot tell whether a background agent did. Run it without detaching it.".into());
        }
        if self.list.is_some() && closed_beside_list(tool) {
            return Err(format!("FORBIDDEN: \"{tool}\" cannot be used by an agent that was given single Password Store entries."));
        }
        if !self.names().contains(&tool) {
            return Err(format!("FORBIDDEN: \"{tool}\" is not attached to this background agent. Name it in your answer: whoever started you can attach it."));
        }
        if tool == "run_tool" && self.files == Files::Read && !reads() {
            return Err("FORBIDDEN: this agent must not change anything, and that tool is not marked as only reading.".into());
        }
        Ok(())
    }

    fn names(&self) -> Vec<&'static str> {
        let mut all = names(&self.given, self.files);
        if self.list.is_some() {
            all.retain(|n| !closed_beside_list(n));
            all.extend(LIST_TOOLS.iter().filter(|n| !all.contains(n)).copied().collect::<Vec<_>>());
        }
        all
    }

    pub fn list(&self) -> Value {
        json!({"ok": true, "tools": self.names()})
    }
}

#[cfg(test)]
mod provider_tool_tests {
    use super::*;

    fn guest(files: Files, given: &[&str], list: bool) -> Guest {
        let given = given.iter().map(|g| g.to_string()).collect();
        Guest { id: "one".into(), pid: 2, cwd: String::new(), files, given, name: "one".into(), owner: String::new(), list: list.then(|| "agent:one".into()) }
    }

    #[test]
    fn ac9_only_an_agent_with_a_handed_entry_can_add_a_provider() {
        for files in [Files::Read, Files::Check, Files::Change] {
            for given in ["all", "sessions"] {
                assert!(!names(&[given.to_string()], files).iter().any(|n| PROVIDER_TOOLS.contains(n)), "{given}");
                for tool in PROVIDER_TOOLS {
                    assert!(guest(files, &[given], false).allows(tool, || true).unwrap_err().starts_with("FORBIDDEN: a background agent c"), "{tool}");
                }
            }
            for tool in PROVIDER_TOOLS {
                assert!(check(&[tool.to_string()], files).is_err(), "{tool}");
            }
            assert!(guest(files, &[], true).allows("background_agent_models", || true).is_err());
        }
        assert!(guest(Files::Change, &[], true).allows("model_provider_propose", || true).is_ok());
        assert!(guest(Files::Read, &[], true).allows("model_provider_propose", || true).is_err());
    }

    #[test]
    fn ac9_nothing_that_would_undo_a_list_stands_beside_it() {
        for tool in ["all", "secrets", "sessions", "schedules", "bridge", "add_secret", "update_secret", "send_to_session", "open_session", "ssh_open", "ssh_add_server", "ssh_update_server", "mcp_add_server", "mcp_update_server"] {
            assert!(beside_list(&[tool.to_string()]).is_err(), "{tool}");
        }
        assert!(beside_list(&["ssh", "mcp", "operations", "run_with_secrets", "http_request"].map(String::from)).is_ok());
        // The groups come without the tools that would send a stored credential elsewhere.
        let g = guest(Files::Change, &["ssh", "mcp"], true);
        for tool in ["ssh_add_server", "ssh_update_server", "mcp_add_server", "mcp_update_server"] {
            assert!(g.allows(tool, || true).unwrap_err().starts_with("FORBIDDEN"), "{tool}");
            assert!(!g.names().contains(&tool), "{tool}");
        }
        assert!(g.allows("ssh_run", || true).is_ok());
    }

    #[test]
    fn no_background_agent_gets_past_conversations() {
        for files in [Files::Read, Files::Check, Files::Change] {
            for tool in HISTORY_TOOLS {
                for given in ["all", "sessions"] {
                    assert!(!names(&[given.to_string()], files).contains(&tool), "{given} {tool}");
                }
                assert!(check(&[tool.to_string()], files).is_err(), "{tool}");
                // A list kept from an older Muya can still name it.
                let guest = Guest { id: "one".into(), pid: 2, cwd: String::new(), files, given: vec!["all".into(), tool.into()], name: String::new(), owner: String::new(), list: None };
                assert!(guest.allows(tool, || true).unwrap_err().contains("past conversations"), "{tool}");
            }
        }
    }
}

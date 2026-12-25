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
/// Only for an agent in a tab: they can never be attached.
pub const PROVIDER_TOOLS: [&str; 2] = ["model_provider_propose", "background_agent_models"];

/// What was said in other conversations is the operator's: it could go to any model a background agent runs on.
pub const HISTORY_TOOLS: [&str; 2] = ["search_history", "read_history"];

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
        if PROVIDER_TOOLS.contains(&tool) {
            return Err("FORBIDDEN: a background agent cannot propose or list model providers.".into());
        }
        if HISTORY_TOOLS.contains(&tool) {
            return Err("FORBIDDEN: a background agent cannot search or read past conversations. Whoever started you can put what you need into the task.".into());
        }
        if self.id.is_empty() {
            return Err("FORBIDDEN: this process was separated from what started it, so Muya cannot tell whether a background agent did. Run it without detaching it.".into());
        }
        if !names(&self.given, self.files).contains(&tool) {
            return Err(format!("FORBIDDEN: \"{tool}\" is not attached to this background agent. Name it in your answer: whoever started you can attach it."));
        }
        if tool == "run_tool" && self.files == Files::Read && !reads() {
            return Err("FORBIDDEN: this agent must not change anything, and that tool is not marked as only reading.".into());
        }
        Ok(())
    }

    pub fn list(&self) -> Value {
        json!({"ok": true, "tools": names(&self.given, self.files)})
    }
}

#[cfg(test)]
mod provider_tool_tests {
    use super::*;

    #[test]
    fn ac44_no_background_agent_has_the_provider_tools() {
        for files in [Files::Read, Files::Check, Files::Change] {
            for given in ["all", "sessions"] {
                let given = vec![given.to_string()];
                assert!(!names(&given, files).iter().any(|n| PROVIDER_TOOLS.contains(n)), "{given:?}");
                // Attached or cut loose from what started it: the same answer.
                for id in ["one", ""] {
                    let guest = Guest { id: id.into(), pid: 2, cwd: String::new(), files, given: given.clone() };
                    for tool in PROVIDER_TOOLS {
                        assert_eq!(guest.allows(tool, || true).unwrap_err(), "FORBIDDEN: a background agent cannot propose or list model providers.");
                    }
                }
            }
            for tool in PROVIDER_TOOLS {
                assert!(check(&[tool.to_string()], files).is_err(), "{tool}");
            }
        }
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
                let guest = Guest { id: "one".into(), pid: 2, cwd: String::new(), files, given: vec!["all".into(), tool.into()] };
                assert!(guest.allows(tool, || true).unwrap_err().contains("past conversations"), "{tool}");
            }
        }
    }
}

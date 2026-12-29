//! Muya's own tools for a background agent. An agent can inherit the operator's defaults, and the caller can attach
//! tools at the start or later. The broker checks every call, not just what the agent sees in the list.

use super::roles::Files;
use muya_tool_catalog::{native_tool_meta, pack, ToolMeta, MUYA_TOOL_META};
use serde_json::{json, Value};

/// What can be attached as a whole, with the words the app shows.
const GROUPS: [(&str, &str); 9] = [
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

pub fn groups() -> impl Iterator<Item = (&'static str, &'static str)> {
    GROUPS.into_iter().chain(pack().filter(|p| (p.available)()).map(|p| (p.group.0, p.title)))
}

/// The tools of the servers connected to Muya. Adding or removing a server has to be attached by its own name.
const MCP: [&str; 4] = ["mcp_list_servers", "search_tools", "describe_tool", "run_tool"];
/// For an agent that can search and run the tools of the connected servers. It is part of the system prompt, so it is there
/// once, for both engines, and again when a closed agent goes on.
const CONNECTED: &str = "The tools of the MCP servers connected to Muya are found with search_tools and called with run_tool(id, arguments). \
1) Search once with the product and the action, for example 'jira read issue'. ";
const NESTED: &str = "2) An id with '::' in it belongs to a system behind a connected gateway: use it with run_tool as it is. \
If no tool fits, look at mcp_list_servers: a server that itself offers a search_tools and a run_tool can have more systems behind it. Search inside it with run_tool(id: '<server>.<its search_tools>'), then use its run_tool as its schema says. ";
const READS: &str = "2) You can call only tools that are marked as only reading, and never the run tool of a server that is itself a gateway. ";
const MISSING: &str = "Tools you were not given cannot be found by searching. Use request_tools to ask for a missing group and give one reason.";
const STORE: &str = "Muya waits by itself for the unlock of its Password Store; an answer that it stayed locked is final.";

pub use muya_tool_catalog::{REQUEST_TOOLS as REQUEST, REQUEST_TOOL_GROUPS as REQUEST_GROUPS};

pub(super) fn request_scope(id: &str, files: Files, limited: bool) -> Vec<&'static str> {
    group(id).into_iter().filter(|n| {
        !matches!(*n, "ssh_add_server" | "ssh_update_server" | "ssh_remove_server" | "mcp_add_server" | "mcp_update_server" | "mcp_remove_server")
            && (!limited || !closed_beside_list(n)) && (files != Files::Read || only_reads(n))
    }).collect()
}

/// What an agent with these tools is told about them.
pub(super) fn guide(given: &[String], files: Files) -> String {
    let has = names(given, files);
    let second = if files == Files::Read { READS } else { NESTED };
    if ["search_tools", "run_tool"].iter().all(|t| has.contains(t)) {
        format!("{CONNECTED}{second}{MISSING} {STORE}")
    } else {
        MISSING.into()
    }
}

/// Defaults can only grant these two groups, even in an edited settings file.
pub(super) fn clean_defaults(mut tools: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    tools.retain(|t| matches!(t.as_str(), "mcp" | "skills") && seen.insert(t.clone()));
    tools
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Attached {
    pub tools: Vec<String>,
    pub by_default: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_tools: bool,
    pub note: String,
}

pub(super) fn resolve(explicit: Option<&[String]>, defaults: Option<&[String]>, has_secrets: bool, files: Files) -> Result<Attached, String> {
    let (wanted, by_default, note) = match (explicit, defaults, has_secrets) {
        (Some(tools), _, _) => (tools, false, ""),
        (None, _, true) => (&[][..], false, "Default tools are not attached when Password Store entries are handed to the agent or crew."),
        (None, Some(tools), false) => (tools, !tools.is_empty(), ""),
        (None, None, false) => (&[][..], false, ""),
    };
    Ok(Attached { tools: check(wanted, files)?, by_default, no_tools: explicit.is_some_and(<[_]>::is_empty), note: note.into() })
}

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
        || native_tool_meta().chain(MUYA_TOOL_META.iter()).any(|m| m.name == name && !m.read_only && matches!(m.group, "sessions" | "schedules" | "bridge"))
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
    MUYA_TOOL_META.iter().chain(native_tool_meta()).filter(|m| m.name != "muya_agent" && !super::manager::OPS.contains(&m.name) && !super::crew_run::OPS.contains(&m.name) && !PROVIDER_TOOLS.contains(&m.name) && !HISTORY_TOOLS.contains(&m.name))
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
        let is_group = w == "all" || groups().any(|(id, _)| id == w);
        if !is_group && !MCP.contains(&w) && !known().any(|m| m.name == w) {
            let groups = groups().map(|(id, _)| id).collect::<Vec<_>>().join(", ");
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
        "gw.search" | "gw.search_inside" | "gw.rerank" => "search_tools",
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
        if self.id.is_empty() {
            return vec![];
        }
        let mut all = names(&self.given, self.files);
        all.push(REQUEST);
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

    #[test]
    fn reach3_resolves_only_allowed_defaults_and_keeps_explicit_choices() {
        let polluted = ["ssh", "all", "mcp", "skills", "mcp", "secrets"].map(String::from).to_vec();
        let cleaned = clean_defaults(polluted);
        assert_eq!(cleaned, ["mcp", "skills"]);
        let pick = |explicit, defaults, secrets| resolve(explicit, defaults, secrets, Files::Change).unwrap();
        assert!(pick(None, None, false).tools.is_empty());
        let inherited = pick(None, Some(&cleaned), false);
        assert!(inherited.by_default && inherited.tools == cleaned);
        assert!(names(&inherited.tools, Files::Read).contains(&"search_tools"));
        let omitted = pick(None, Some(&cleaned), true);
        assert!(!omitted.by_default && omitted.tools.is_empty() && omitted.note.contains("Password Store"));
        let explicit_none = pick(Some(&[]), Some(&cleaned), false);
        assert!(!explicit_none.by_default && explicit_none.tools.is_empty());
        let mcp = ["mcp".into()];
        assert_eq!(pick(Some(&mcp), Some(&cleaned), true).tools, mcp);
    }

    #[test]
    fn reach3_guidance_respects_a_read_only_duty() {
        let mcp = ["mcp".into()];
        let read = guide(&mcp, Files::Read);
        assert!(read.contains("marked as only reading") && !read.contains(NESTED), "{read}");
        assert!(guide(&mcp, Files::Change).contains(NESTED));
    }

    #[test]
    fn reach3_both_engines_get_the_connected_guidance() {
        use crate::background::{claude, pi, pi_setup::PiHome, Permission};
        let files = Files::Read;
        let role_text = guide(&["mcp".into()], files);
        let claude = claude::Spec { bin: String::new(), muya: None, cwd: "/example".into(), env: vec![], model: String::new(), project_rules: false, permission: Permission::Auto, role_text: role_text.clone(), files };
        let pi = pi::Spec { access: None, tools: true, command: vec![], home: PiHome::new(std::path::Path::new("/example")), cwd: "/example".into(), env: vec![], model: String::new(), project_rules: false, permission: Permission::Auto, role_text, files, thinking: String::new(), gate_limit: std::time::Duration::from_secs(1) };
        for args in [claude::args(&claude, "sid", false), pi::args(&pi, "sid")] {
            let prompt = &args.windows(2).find(|w| w[0] == "--system-prompt").unwrap()[1];
            assert_eq!(prompt.matches(CONNECTED).count(), 1);
            assert_eq!(prompt.matches(REQUEST).count(), 1);
            assert!(prompt.contains(READS));
            assert!(prompt.contains("Muya waits by itself") && prompt.contains("stayed locked is final") && !prompt.contains("Unlock the vault"));
        }
    }

    #[test]
    fn only_an_agent_that_can_search_and_run_is_told_how() {
        let told = |given: &[&str], files| guide(&given.iter().map(|g| g.to_string()).collect::<Vec<_>>(), files).contains(CONNECTED);
        for files in [Files::Read, Files::Check, Files::Change] {
            assert!(told(&["mcp"], files) && told(&["all"], files) && told(&["run_tool", "search_tools"], files));
            assert!(!told(&[], files) && !told(&["skills"], files) && !told(&["search_tools"], files) && !told(&["run_tool"], files));
        }
        assert!(!told(&["ssh", "secrets"], Files::Change));
    }

    #[test]
    fn connected_instructions_for_both_engines_use_exact_inner_ids() {
        let guide = guide(&["mcp".into()], Files::Change);
        assert!(guide.contains("An id with '::' in it") && guide.contains("Search inside it with run_tool"));
        for engine in [include_str!("claude.rs"), include_str!("pi.rs")] {
            assert!(engine.contains("instructions(&spec.role_text)"), "the role guidance must reach the engine");
        }
        assert!(guest(Files::Read, &["mcp"], false).allows("gw.search_inside", || false).is_ok());
        assert!(guest(Files::Read, &[], false).allows("gw.search_inside", || true).is_err());
    }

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

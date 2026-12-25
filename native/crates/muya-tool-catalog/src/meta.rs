//! Per-tool metadata of the 45 tools (PRD §7.1 "Tool groups", AC-14). The hints are advisory, never controls.

/// What the catalog knows about a tool beyond its schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolMeta {
    pub name: &'static str,
    pub read_only: bool,
    /// `None`: unknown, because the tool's default behaviour is to run or type caller-chosen text as a command.
    pub destructive: Option<bool>,
    pub group: &'static str,
}

/// The groups in digest order, with the one phrase the digest shows for each.
pub const GROUPS: [(&str, &str); 10] = [
    ("ssh", "servers, remote commands, file copy"),
    ("sessions", "agents, their sessions and terminal tabs"),
    ("secrets", "stored secrets, authenticated requests"),
    ("operations", "operator-defined operations"),
    ("schedules", "scheduled prompts"),
    ("bridge", "remote Claude bridge"),
    ("misc", "usage limits, plan board"),
    ("mcp", "servers in Muya's MCP gateway"),
    ("resources", "installed agents, skills, hooks, plugins"),
    ("crews", "teams of agents"),
];

const fn m(name: &'static str, read_only: bool, destructive: Option<bool>, group: &'static str) -> ToolMeta {
    ToolMeta { name, read_only, destructive, group }
}

/// One row per tool, in catalog order.
pub const MUYA_TOOL_META: [ToolMeta; 45] = [
    m("ssh_list_servers", true, Some(false), "ssh"),
    m("ssh_open", false, Some(false), "ssh"),
    m("ssh_send", false, None, "ssh"),
    m("ssh_session_open", false, Some(false), "ssh"),
    m("ssh_session_exec", false, None, "ssh"),
    m("ssh_session_close", false, Some(true), "ssh"),
    m("ssh_run", false, None, "ssh"),
    m("open_session", false, Some(false), "sessions"),
    m("list_sessions", true, Some(false), "sessions"),
    m("read_session", true, Some(false), "sessions"),
    m("send_to_session", false, Some(false), "sessions"),
    m("close_session", false, Some(true), "sessions"),
    m("open_terminal", false, Some(false), "sessions"),
    m("send_terminal", false, None, "sessions"),
    m("broadcast", false, None, "sessions"),
    m("compact_session", false, Some(true), "sessions"),
    m("usage", true, Some(false), "misc"),
    m("bridge_listen", false, Some(false), "bridge"),
    m("bridge_invite", false, Some(false), "bridge"),
    m("bridge_connect", false, Some(false), "bridge"),
    m("bridge_confirm", false, Some(false), "bridge"),
    m("bridge_peers", true, Some(false), "bridge"),
    m("bridge_send", false, Some(false), "bridge"),
    m("bridge_revoke", false, Some(true), "bridge"),
    m("track_plan", false, Some(false), "misc"),
    m("ssh_add_server", false, Some(false), "ssh"),
    m("ssh_update_server", false, Some(false), "ssh"),
    m("ssh_remove_server", false, Some(true), "ssh"),
    m("ssh_list_psmp_profiles", true, Some(false), "ssh"),
    m("ssh_scp", false, Some(true), "ssh"),
    m("list_secrets", true, Some(false), "secrets"),
    m("add_secret", false, Some(false), "secrets"),
    m("get_secret", false, Some(false), "secrets"),
    m("update_secret", false, Some(true), "secrets"),
    m("run_with_secrets", false, None, "secrets"),
    m("http_request", false, None, "secrets"),
    m("list_operations", true, Some(false), "operations"),
    m("run_operation", false, None, "operations"),
    m("schedules_list", true, Some(false), "schedules"),
    m("schedule_create", false, Some(false), "schedules"),
    m("schedule_update", false, Some(false), "schedules"),
    m("schedule_set_enabled", false, Some(false), "schedules"),
    m("schedule_delete", false, Some(true), "schedules"),
    m("schedule_run_now", false, Some(false), "schedules"),
    m("schedule_history", true, Some(false), "schedules"),
];

/// The Muya 5 tools after the 45, in the order of `native_tools_json`.
pub const NATIVE_TOOL_META: [ToolMeta; 23] = [
    m("mcp_add_server", false, Some(false), "mcp"),
    m("mcp_update_server", false, Some(true), "mcp"),
    m("mcp_list_servers", true, Some(false), "mcp"),
    m("mcp_remove_server", false, Some(true), "mcp"),
    m("list_terminals", true, Some(false), "sessions"),
    m("start_background_agent", false, Some(false), "sessions"),
    m("read_background_agents", true, Some(false), "sessions"),
    m("send_to_background_agent", false, Some(false), "sessions"),
    m("stop_background_agent", false, Some(true), "sessions"),
    m("list_crews", true, Some(false), "crews"),
    m("save_crew", false, Some(true), "crews"),
    m("run_crew", false, Some(false), "crews"),
    m("read_crew_run", true, Some(false), "crews"),
    m("continue_crew_run", false, Some(false), "crews"),
    m("stop_crew_run", false, Some(true), "crews"),
    m("search_resources", true, Some(false), "resources"),
    m("read_resource", true, Some(false), "resources"),
    m("load_resources", true, Some(false), "resources"),
    m("muya_agent", false, Some(false), "sessions"),
    m("search_history", true, Some(false), "sessions"),
    m("read_history", true, Some(false), "sessions"),
    m("model_provider_propose", false, Some(false), "sessions"),
    m("background_agent_models", true, Some(false), "sessions"),
];

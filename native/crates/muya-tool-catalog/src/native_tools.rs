//! The Muya tools that exist only in Muya 5 (classic has no counterpart), listed after the 45 classic ones.
//! `muya_tools.rs` and its golden stay frozen; these are appended behind them.

use serde_json::{json, Value};

/// `mcp_add_server`, `mcp_update_server`, `mcp_list_servers`, `mcp_remove_server`, `list_terminals`, the four
/// background agent tools, the three for installed skills and agents the one for a model provider proposal and the model list.
pub fn native_tools_json() -> Value {
    json!({
        "tools": [
            {
                "name": "mcp_add_server",
                "description": "Add an MCP server to Muya's gateway so agents reach its tools through search_tools and run_tool. Give `url` (remote https) or `program` (local, sandboxed). A credential is never a value: name a vault secret in `secret` and say how to send it in `sendAs`: \"bearer\", \"header:<Name>\" or \"query:<param>\"; a local server takes secrets as `env` {VAR: secret name}. The server starts PENDING: nothing connects, starts or sends a credential, and none of its tools is offered, until the operator approves it in Muya > Settings > MCP (the operator is notified). Refused: an existing name (any case), an unknown secret, a host that is loopback/private, an unverified caller.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "Unique server name: letters, numbers, underscores or hyphens (becomes the `<name>.` prefix of its tool ids). Not \"muya\"." },
                        "url": { "type": "string", "description": "Remote server address (https; no key in it). Use with `secret` + `sendAs` when it needs a credential." },
                        "program": { "type": "string", "description": "Local server: a command name or an absolute path. Starts only when a tool of it is used." },
                        "args": { "type": "array", "items": { "type": "string" }, "description": "Arguments of `program`." },
                        "env": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Local server: environment variable -> NAME of a vault secret (never a value)." },
                        "secret": { "type": "string", "description": "Remote server: NAME of the vault secret that is its credential (from list_secrets)." },
                        "sendAs": { "type": "string", "description": "How the remote server takes the secret: \"bearer\", \"header:<Name>\" or \"query:<param>\" (tavilyApiKey, apiKey, api_key, key, token, access_token, accessKey)." }
                    },
                    "required": ["name"],
                    "additionalProperties": false
                }
            },
            {
                "name": "mcp_update_server",
                "description": "Edit a gateway server an agent added; give only the fields to change: `url` (remote), `program`, `args`, `env` (local), the credential (`secret`, `sendAs`, or `sendAs` \"none\" to drop it) or `enabled`. Same checks as adding. Changing url/program/args/env/credential switches the server off and back to pending: the operator must approve it again; you cannot turn a pending server on, only off. Servers the operator added are edited in Settings > MCP. No rename: remove and add.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "The server's name (from mcp_list_servers)." },
                        "url": { "type": "string", "description": "New address of a remote server (https; no key in it)." },
                        "program": { "type": "string", "description": "New command (name or absolute path) of a local server." },
                        "args": { "type": "array", "items": { "type": "string" }, "description": "New argument list of a local server." },
                        "env": { "type": "object", "additionalProperties": { "type": "string" }, "description": "New environment of a local server: variable -> NAME of a vault secret (never a value)." },
                        "secret": { "type": "string", "description": "NAME of the vault secret that is the remote server's credential." },
                        "sendAs": { "type": "string", "description": "\"bearer\", \"header:<Name>\", \"query:<param>\", or \"none\" to drop the credential." },
                        "enabled": { "type": "boolean", "description": "Turn the server on (true) or off (false)." }
                    },
                    "required": ["name"],
                    "additionalProperties": false
                }
            },
            {
                "name": "mcp_list_servers",
                "description": "List the servers in Muya's gateway: name, kind (local/remote), enabled, status, tool count, auth method and whether an agent added it (addedByAgent). For servers an agent added it also shows pendingApproval, the address or command and the tool ids. Operator servers appear by name only. Never returns a credential or a vault name.",
                "inputSchema": { "type": "object", "additionalProperties": false }
            },
            {
                "name": "mcp_remove_server",
                "description": "Remove a gateway server that an agent added with mcp_add_server. A server the operator added is refused: only the operator removes those, in Settings > MCP.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "name": { "type": "string", "description": "The server's name (from mcp_list_servers)." } },
                    "required": ["name"],
                    "additionalProperties": false
                }
            },
            {
                "name": "list_terminals",
                "description": "List EVERY terminal tab of this Muya: plain shells and tabs where claude, codex or opencode runs, including one an operator started by hand (list_sessions lists Claude sessions only). Use it to find the tab to use with send_terminal (type into it) or read_session (target \"shell:<id>\", read its screen). Each row: id (the number those tools accept), name, kind (shell, claude, codex, opencode), cwd, waitingFor (what a blocked tab waits on, else null), isCurrent (true for the tab you run in, if any) and claudeSession (the session id of a Claude tab, to match list_sessions). Read-only; no arguments.",
                "inputSchema": { "type": "object", "additionalProperties": false }
            },
            {
                "name": "start_background_agent",
                "description": "Hand a task to a new agent that runs in the background: no terminal tab opens. It starts lean (only file and shell tools, none of your MCP servers, skills or settings), so put everything it needs in `task` and attach the Muya tools the task needs with `tools`. It works without asking: claude with permission checks off, pi with a shell that writes only in `cwd` and has no network, where a command that needs more asks. Questions go to the operator; you cannot answer them. Read the result with read_background_agents, then close it. For an agent the user wants to watch in a tab, use open_session.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "Short name (1-64 characters); later the `target` of the other background agent tools." },
                        "task": { "type": "string", "description": "The whole task, with the context and the result you expect." },
                        "cwd": { "type": "string", "description": "Full path of the existing folder it works in." },
                        "role": { "type": "string", "enum": ["planner", "worker", "verifier", "recheck"], "description": "A ready-made agent: planner (plan only), worker (does one task), verifier (tests the result against the task), recheck (independent look for mistakes). It brings its instructions, engine and model. planner and recheck cannot change files. Give verifier the original task and recheck the change itself, without your conclusions." },
                        "engine": { "type": "string", "enum": ["claude", "pi"], "description": "Default: the role's choice, else claude, or pi when the operator set a custom default model. claude uses the operator's Claude Code sign-in. pi uses the operator's ChatGPT plan, another sign-in or key set up in Pi, or a model the operator added under Agents › Configuration; the operator sets Pi up once on Muya's Agents page." },
                        "model": { "type": "string", "description": "Leave it out unless the user asked for a certain model or the task clearly needs one. Then take a name from background_agent_models, exactly as listed; prefer an alias, which follows new versions. Default: the engine's own default." },
                        "projectRules": { "type": "boolean", "description": "Also load that folder's CLAUDE.md (pi: AGENTS.md and CLAUDE.md) and, for claude, its project settings. Default false." },
                        "tools": { "type": "array", "items": { "type": "string" }, "description": "Muya tools to attach. Groups: ssh, secrets (used by name, the values stay hidden), mcp (the servers connected to Muya), skills (find and load installed skills), sessions, operations, schedules, bridge, misc; all; or single tool names such as ssh_run. Each costs it tokens, so attach what the task needs. They run outside its sandbox. planner and recheck get only the ones that read. More can be attached later with send_to_background_agent." }
                    },
                    "required": ["name", "task", "cwd"],
                    "additionalProperties": false
                }
            },
            {
                "name": "read_background_agents",
                "description": "The background agents you started: state (starting, working, waiting = the operator must answer a permission question, idle = finished its turn, closed, failed), last reply and error. Give `target` for one agent, and `waitSeconds` to wait until it stops working.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "target": { "type": "string", "description": "Name or id of one agent. Without it: all of yours." },
                        "waitSeconds": { "type": "integer", "description": "With `target`: wait up to this long (0-50) for it to finish or to need the operator." }
                    },
                    "additionalProperties": false
                }
            },
            {
                "name": "send_to_background_agent",
                "description": "Send a message to a background agent you started. While it works, it reads the message at its next step; when idle it starts a new turn; when closed it is reopened with its conversation.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "target": { "type": "string", "description": "Name or id of the agent." },
                        "text": { "type": "string", "description": "The message." },
                        "tools": { "type": "array", "items": { "type": "string" }, "description": "More Muya tools to attach first, as in start_background_agent. The agent must be idle or closed: it is opened again with its conversation." }
                    },
                    "required": ["target", "text"],
                    "additionalProperties": false
                }
            },
            {
                "name": "stop_background_agent",
                "description": "Stop the current work of a background agent you started; it stays open for a new message. With `close: true` its process ends too. The conversation is kept either way.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "target": { "type": "string", "description": "Name or id of the agent." },
                        "close": { "type": "boolean", "description": "Also end its process. Default false." }
                    },
                    "required": ["target"],
                    "additionalProperties": false
                }
            },
            {
                "name": "search_resources",
                "description": "Find installed local agents, skills, hooks and plugins in Muya Resources by name, purpose or event. Omit query to list. Optionally narrow by kind and provider. Use the returned ID with read_resource to read a skill's SKILL.md or inspect the selected resource.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "maxLength": 256, "description": "Words from the resource name or description. Omit to list." },
                        "kind": { "type": "string", "enum": ["agent", "skill", "hook", "plugin"] },
                        "provider": { "type": "string", "enum": ["claude", "codex", "opencode"] },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 15 },
                        "offset": { "type": "integer", "minimum": 0, "description": "Use nextOffset from the previous page with the same query and filters." }
                    },
                    "additionalProperties": false
                }
            },
            {
                "name": "read_resource",
                "description": "Inspect a resource by inventory id (hook and plugin metadata only), or read a relative .md/.txt reference with load_id and relative_path. For multiple loaded skills also pass the skill id.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "load_id": { "type": "string" },
                        "relative_path": { "type": "string" }
                    },
                    "additionalProperties": false
                }
            },
            {
                "name": "load_resources",
                "description": "Load one to five installed skills and an optional agent profile by exact search_resources IDs into this Muya session. Instructions grant no permission. Use the returned load_id with read_resource for references.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "profile_id": { "type": "string" },
                        "skill_ids": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 5 }
                    },
                    "required": ["skill_ids"],
                    "additionalProperties": false
                }
            },
            {
                "name": "model_provider_propose",
                "description": "Propose a model provider for Muya's background agents (an OpenAI- or Anthropic-compatible server). It only waits: the operator reviews the address in Muya › Agents › Configuration, enters the key there and approves it. Never send a key, token or header value: a proposal that holds one is refused. You cannot edit, approve, enable or remove a provider. Proposing the same name again replaces your waiting proposal. At most 3 of yours and 8 in all wait at once.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "Short name of the provider (1-64 characters)." },
                        "api": { "type": "string", "enum": ["openai-completions", "openai-responses", "anthropic-messages"], "description": "The API the server speaks." },
                        "url": { "type": "string", "description": "Base address, https://… (http:// only on this Mac or inside the network). No user name, password or key in it." },
                        "models": { "type": "array", "items": { "type": "object", "properties": { "id": { "type": "string" }, "contextWindow": { "type": "integer" }, "maxTokens": { "type": "integer" } }, "required": ["id"], "additionalProperties": false }, "description": "The model ids the server offers, at least one." },
                        "auth": { "type": "string", "enum": ["bearer", "x-api-key", "none"], "description": "How the key is sent; default bearer. none for a server without a key." },
                        "headerNames": { "type": "array", "items": { "type": "string" }, "description": "Names of extra headers the server needs. The operator enters their values." },
                        "note": { "type": "string", "description": "Why, in a sentence; the operator reads it (200 characters)." }
                    },
                    "required": ["name", "api", "url", "models"],
                    "additionalProperties": false
                }
            },
            {
                "name": "background_agent_models",
                "description": "The models a background agent can be started with, read live from this Mac: per engine the names exactly as `model` of start_background_agent takes them (Claude Code's aliases with the full model id behind each, Pi's provider/model names) and the operator's model providers with their state. Call it before you name a model. An engine that cannot answer says why. No address and no key.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "engine": { "type": "string", "enum": ["claude", "pi"], "description": "Ask for this engine only. Default: both." } },
                    "additionalProperties": false
                }
            }
        ]
    })
}

//! The Muya tools that exist only in Muya 5 (classic has no counterpart), listed after the 45 classic ones.
//! `muya_tools.rs` and its golden stay frozen; these are appended behind them.

use serde_json::{json, Value};

/// `mcp_add_server`, `mcp_update_server`, `mcp_list_servers`, `mcp_remove_server`, `list_terminals`.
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
            }
        ]
    })
}

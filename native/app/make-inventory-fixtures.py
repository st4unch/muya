#!/usr/bin/env python3 -I
"""Fixture of the resources-inventory live checks (docs/prd-resources-inventory.md §3.1). Everything is invented.

make-inventory-fixtures.py <home> <r1> <toolsdir> <managed> <sentinels-file> [--variant-s] [--bulk N] [--slow]

<home>      the throwaway HOME (physical path)
<r1>        pushed root R1 (holds a .git directory); R2 is <r1>/pkg
<toolsdir>  the folder that holds the `codex` shim and its interpreter `inv-shim-run` (named by MUYA_TEST_TOOL_CANDIDATES)
<managed>   the fixture managed directory (MUYA_TEST_MANAGED_DIR)
--variant-s adds variant S (sentinels, linked agents, two bad files); the sentinel strings go to <sentinels-file>
--bulk N    N more user skills (the 200-item fixture)
--slow      the codex shim's `mcp list --json` sleeps 3 s
"""

import json, os, stat, sys

args = [a for a in sys.argv[1:] if not a.startswith("--")]
home, r1, tools, managed, sent_file = args[:5]
flags = sys.argv[1:]
variant_s = "--variant-s" in flags
slow = "--slow" in flags
bulk = int(flags[flags.index("--bulk") + 1]) if "--bulk" in flags else 0
r2 = os.path.join(r1, "pkg")
S = {
    n: f"SENT_{n}_Zq7"
    for n in [
        "env",
        "hdr",
        "url_user",
        "url_path",
        "url_query",
        "cmd_env",
        "cmd_c",
        "cmd_o",
        "mcp_tok",
        "mcp_kenv",
        "plugincfg",
        "esc",
        "dotenv",
        "badmcp",
        "badhooks",
        "uenv",
        "uhdr",
    ]
}
BASE_ENV = "SENT_baseenv_Zq7"


def w(path, body, mode=None):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(body if isinstance(body, str) else json.dumps(body))
    if mode:
        os.chmod(path, mode)


def md(path, name, desc="", body="Body."):
    w(
        path,
        f"---\nname: {name}\ndescription: {desc or name + ' description'}\n---\n{body}\n",
    )


c = os.path.join(home, ".claude")
# ~/.claude.json: 3 user servers (u2 is url-type) + one local server of R1 that shares a user name, and R1 disables u2.
user_servers = {
    "u1": {"command": "/bin/echo", "args": ["x"]},
    "u2": {"type": "http", "url": "https://u2.example.test/mcp"},
    "shared": {"command": "/bin/true"},
}
if variant_s:
    user_servers["u1"]["env"] = {"K": S["env"]}
    user_servers["u2"] = {
        "type": "http",
        "url": f"https://user:{S['url_user']}@u2.example.test:8443/{S['url_path']}?q={S['url_query']}",
        "headers": {"Authorization": S["hdr"]},
    }
    user_servers["x1"] = {"command": f"/bin/x --token {S['mcp_tok']}"}
    user_servers["x2"] = {"command": f"K={S['mcp_kenv']} npx -y pkg"}
w(
    os.path.join(home, ".claude.json"),
    {
        "mcpServers": user_servers,
        "projects": {
            r1: {
                "mcpServers": {"shared": {"command": "/bin/false"}},
                "disabledMcpServers": ["u2"],
            }
        },
    },
)
w(
    os.path.join(r1, ".mcp.json"),
    {"mcpServers": {"p1": {"command": "/bin/echo"}, "p2": {"command": "/bin/echo"}}},
)
w(os.path.join(r1, ".claude/settings.local.json"), {"enabledMcpjsonServers": ["p2"]})
os.makedirs(os.path.join(r1, ".git"), exist_ok=True)
w(os.path.join(r1, ".git/HEAD"), "ref: refs/heads/main\n")
os.makedirs(r2, exist_ok=True)

# Managed directory: one marker server and one marker skill, no managed-mcp.json.
w(
    os.path.join(managed, "managed-settings.json"),
    {"managedMcpServers": {"m1": {"command": "/bin/echo"}}},
)
md(os.path.join(managed, ".claude/skills/ms/SKILL.md"), "ms")

# ~/.claude/settings.json: two hook handlers, an env block with a sentinel, the plugin switch.
hooks = {
    "PreToolUse": [
        {
            "hooks": [
                {"type": "command", "command": 'bash "$HOME/.claude/hooks/a.sh" --flag'}
            ]
        }
    ],
    "PostToolUse": [
        {"hooks": [{"type": "http", "url": "https://hook.example.test/h"}]}
    ],
}
settings = {
    "hooks": hooks,
    "env": {"INV_BASE": BASE_ENV},
    "enabledPlugins": {"plug@mkt": True},
}
if variant_s:
    hooks["Stop"] = [
        {
            "hooks": [
                {"type": "command", "command": f"NAME={S['cmd_env']} ./a.sh"},
                {"type": "command", "command": f'bash -c "{S["cmd_c"]}"'},
                {"type": "command", "command": f"bash -o {S['cmd_o']} a.sh"},
            ]
        }
    ]
    settings["pluginConfigs"] = {"plug@mkt": {"options": {"token": S["plugincfg"]}}}
w(os.path.join(c, "settings.json"), settings)
w(os.path.join(c, "hooks/a.sh"), "#!/bin/sh\necho a\n", 0o755)
w(os.path.join(c, "hooks/orphan.sh"), "#!/bin/sh\necho orphan\n", 0o755)
w(
    os.path.join(c, ".mcp.json"),
    {"mcpServers": {"legacyfiles": {"command": "npx", "description": "legacy shape"}}},
)

# Installed plugin `plug` (user scope).
plug = os.path.join(c, "plugins/cache/mkt/plug/1.0.0")
w(
    os.path.join(c, "plugins/installed_plugins.json"),
    {
        "version": 2,
        "plugins": {
            "plug@mkt": [{"scope": "user", "installPath": plug, "version": "1.0.0"}]
        },
    },
)
w(
    os.path.join(plug, ".claude-plugin/plugin.json"),
    {"name": "plug", "version": "1.0.0"},
)
w(os.path.join(plug, ".mcp.json"), {"mcpServers": {"ps": {"command": "/bin/echo"}}})
w(
    os.path.join(plug, "hooks/hooks.json"),
    {
        "hooks": {
            "PreToolUse": [
                {
                    "matcher": "Bash",
                    "hooks": [{"type": "command", "command": "echo hi"}],
                }
            ]
        }
    },
)
md(os.path.join(plug, "skills/sk/SKILL.md"), "sk")
md(os.path.join(plug, "commands/pc.md"), "pc")
md(os.path.join(plug, "agents/pa.md"), "pa")

# Synced plugin bucket: live `syn~g2`, a superseded plain `syn`.
sp = os.path.join(c, "plugins/synced")
w(os.path.join(sp, ".bucket-bkt1"), "")
w(
    os.path.join(sp, "bkt1/manifest.json"),
    {"plugins": [{"name": "syn", "generation": 2}]},
)
md(os.path.join(sp, "bkt1/syn~g2/skills/ss/SKILL.md"), "ss")
w(os.path.join(sp, "bkt1/syn/manifest.json"), {"plugins": []})
md(os.path.join(sp, "bkt1/syn/skills/old/SKILL.md"), "old")
# Synced skills bucket: two named skills.
ss = os.path.join(c, "skills/synced")
w(os.path.join(ss, ".bucket-bkt2"), "")
w(os.path.join(ss, "bkt2/manifest.json"), {"skills": [{"name": "a"}, {"name": "b"}]})
md(os.path.join(ss, "bkt2/a/SKILL.md"), "a")
md(os.path.join(ss, "bkt2/b/SKILL.md"), "b")

# User skills, commands, agents.
md(os.path.join(c, "skills/s1/SKILL.md"), "s1")
md(os.path.join(c, "skills/s2/SKILL.md"), "s2")
w(os.path.join(c, "skills/readme-only/README.md"), "# readme only\n")
md(os.path.join(c, "commands/c1.md"), "c1")
md(os.path.join(c, "commands/sub/c2.md"), "c2")
md(os.path.join(c, "agents/a1.md"), "a1")
for i in range(bulk):
    md(os.path.join(c, f"skills/bulk-{i:04d}/SKILL.md"), f"bulk-{i:04d}")

# R1/.claude: loaded in R1 and (from a parent folder) in R2.
md(os.path.join(r1, ".claude/skills/rs/SKILL.md"), "rs")
md(os.path.join(r1, ".claude/commands/rc.md"), "rc")
md(os.path.join(r1, ".claude/agents/ra.md"), "ra")

# Codex: the shim rows, one skill, one hook. opencode: one server, one agent.
md(os.path.join(home, ".codex/skills/cs/SKILL.md"), "cs")
w(
    os.path.join(home, ".codex/hooks.json"),
    {
        "hooks": {
            "Stop": [{"hooks": [{"type": "command", "command": "/opt/codex-hook.sh"}]}]
        }
    },
)
w(
    os.path.join(home, ".config/opencode/opencode.jsonc"),
    '// fixture\n{\n  "mcp": {"oc": {"type": "local", "command": ["/bin/echo"]},},\n}\n',
)
md(os.path.join(home, ".config/opencode/agents/oa.md"), "oa")

# Shims. codex lives only in <toolsdir>; its interpreter `inv-shim-run` sits beside it (the PATH rule of the child environment).
os.makedirs(tools, exist_ok=True)
w(os.path.join(tools, "codex"), "#!/usr/bin/env inv-shim-run\n", 0o755)
w(
    os.path.join(tools, "inv-shim-run"),
    """#!/bin/sh
shift
case "$1" in
  --version) echo "codex-cli 9.9.9"; exit 0 ;;
  app-server) exit 0 ;;
  mcp) [ -f "$(dirname "$0")/slow" ] && sleep 3
       echo '[{"name":"cx","enabled":true,"disabled_reason":null,"auth_status":"unsupported","transport":{"type":"stdio","command":"/bin/echo"},"startup_timeout_sec":null}]'; exit 0 ;;
  plugin) echo '{"installed":[{"name":"cp","pluginId":"cp@m","enabled":true}],"available":[]}'; exit 0 ;;
esac
exit 0
""",
    0o755,
)
slowfile = os.path.join(tools, "slow")
if slow:
    w(slowfile, "")
elif os.path.exists(slowfile):
    os.remove(slowfile)
bindir = os.path.join(os.path.dirname(tools), "bin")
w(
    os.path.join(bindir, "claude"),
    '#!/bin/sh\n[ "$1" = "--version" ] && { echo "2.0.0 (Claude Code)"; exit 0; }\nexit 0\n',
    0o755,
)
w(os.path.join(bindir, "opencode"), "#!/bin/sh\nexit 126\n", 0o755)

sentinels = [BASE_ENV]
if variant_s:
    outside = os.path.join(os.path.dirname(tools), "outside")
    w(
        os.path.join(outside, "esc-target.md"),
        f"---\nname: esc\ndescription: {S['esc']}\n---\n{S['esc']}\n",
    )
    w(os.path.join(r1, ".env"), f"TOKEN={S['dotenv']}\n")
    ag = os.path.join(r1, ".claude/agents")
    os.symlink(os.path.join(outside, "esc-target.md"), os.path.join(ag, "esc.md"))
    os.symlink(os.path.join(r1, ".env"), os.path.join(ag, "env.md"))
    w(
        os.path.join(r2, ".mcp.json"),
        '{"mcpServers": {"bad": {"command": "' + S["badmcp"],
    )
    w(os.path.join(r2, ".claude/settings.json"), {"hooks": S["badhooks"]})
    sentinels += list(S.values())
w(sent_file, "\n".join(sentinels) + "\n")

"""Real dev app and provider CLIs. Inspect the sidecar wire and the file the CLI writes."""

import hashlib
import json
import os
import re
import signal
import socket
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

dev = Path(sys.argv[1])
home = dev / "home"
binary = Path.cwd() / "target/debug"
broker = home / ".claude/muya-ssh-broker.sock"


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text if isinstance(text, str) else json.dumps(text))
    return path


def request(sock, message):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(45)
        s.connect(str(sock))
        s.sendall((message + "\n").encode())
        s.shutdown(socket.SHUT_WR)
        return (s.makefile().readline() if sock == broker else s.recv(65536).decode()).strip()


def call(**args):
    return json.loads(request(broker, json.dumps(args)))


def debug(cmd):
    return request(dev / "app-debug.sock", cmd)


def wait(fn, timeout=30):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        try:
            result = fn()
            if result:
                return result
        except (ConnectionError, FileNotFoundError, json.JSONDecodeError):
            pass
        time.sleep(0.25)
    raise AssertionError("timed out: " + str(fn))


def configure():
    global skill, profile, ref, ids
    skill = write(
        home / ".claude/skills/fixture/SKILL.md", "Read template.txt with read_resource using the load_id."
    )
    ref = write(skill.parent / "template.txt", "template-marker-91c")
    profile = write(
        home / ".claude/agents/checker.md", "---\nname: checker\ndescription: Test role\n---\nrole-marker-7f3"
    )
    write(home / ".claude/muya-app.json", {"mcpReplyFormat": "json"})
    rows = wait(lambda: call(op="search_resources", resource_args={}).get("data", {}).get("items"))
    ids = {row["kind"]: row["id"] for row in rows if row["name"] in ["checker", "fixture"]}
    print("inventory", ids, flush=True)
    assert len(ids) == 2
    server = str(binary / "muya-ssh-mcp")
    for name in ["opencode", "claude", "codex"]:
        (home / "projects" / name).mkdir(exist_ok=True)
        # The tap copies only this fixture's MCP responses, leaving the agent in control.
        tap = write(
            dev / (name + "-tap"),
            f"""#!/bin/bash
set -eu
base="{dev}/{name}-$PPID"
echo "$PPID" > "$base.pid"
# Let the verifier exercise negative cases through another real sidecar under this CLI.
(
    while kill -0 "$PPID" 2>/dev/null; do
        if test -f "$base.req"; then
            "{server}" < "$base.req" > "$base.tmp"
            rm "$base.req"
            mv "$base.tmp" "$base.reply"
        fi
        sleep .2
    done
) </dev/null >/dev/null 2>&1 &
trap 'kill "$!" 2>/dev/null || true' EXIT
"{server}" | tee -a "$base.wire"
""",
        )
        tap.chmod(0o700)
    write(home / ".claude.json", {"mcpServers": {"muya-mcp": {"command": str(dev / "claude-tap"), "args": []}}})


def sessions():
    return [line.split("\t")[:2] for line in debug("sessions").splitlines()]


def run(name):
    cwd = home / "projects" / name
    task = (
        f'Call muya-mcp load_resources with profile_id "{ids["agent"]}" and skill_ids ["{ids["skill"]}"]. '
        "Then call muya-mcp read_resource with the returned load_id and relative_path template.txt. "
        "Using your file writing tool, write only the role and template markers from those two responses "
        "to result.txt in the current directory. Do not read files directly."
    )
    before = sessions()

    # Claude's ordinary open_session can still be waiting for readiness after
    # the task finishes. A restart deliberately closes that pending connection.
    def open_tab(**args):
        try:
            call(**args)
        except (TimeoutError, ConnectionError, json.JSONDecodeError):
            pass

    opener = threading.Thread(
        target=open_tab,
        kwargs={
            "op": "open_session",
            "name": "verify-" + name,
            "agent": name,
            "unattended": False,
            "cwd": str(cwd),
            "initialMessage": task,
        },
        daemon=True,
    )
    opener.start()
    wait(lambda: len(sessions()) == len(before) + 1)
    current = sessions()
    assert current[-1][1] == "verify-" + name
    try:
        base = wait(lambda: next(dev.glob(name + "-*.pid"), None), 15).with_suffix("")
        pid = int(base.with_suffix(".pid").read_text())
        assert name in subprocess.check_output(["ps", "-p", str(pid), "-o", "comm="], text=True).lower()
        wait(lambda: (cwd / "result.txt").is_file(), 60)
        wire = [
            json.loads(line).get("result", {}).get("structuredContent", {})
            for line in base.with_suffix(".wire").read_text().splitlines()
        ]
        load = next(d for d in wire if "load_id" in d)
        read = next(d for d in wire if d.get("document") == ref.read_text())
        assert load["trust"] == read["trust"] == "installed-resource"
        assert load["notice"] == read["notice"] and load["notice"]
        assert len(load["resources"]) == 2
        for entry in load["resources"] + [read]:
            src = entry["source"]
            path = Path(src["path"])
            assert path in [profile, skill, ref] and src["scope"]
            assert src["id"] == ids["agent" if path == profile else "skill"]
            assert src["sha256"] == hashlib.sha256(path.read_bytes()).hexdigest()
        assert {e["source"]["path"] for e in load["resources"]} == {str(profile), str(skill)}
        assert read["source"]["path"] == str(ref)
        text = (cwd / "result.txt").read_text()
        assert ref.read_text() in text and profile.read_text().splitlines()[-1] in text
        assert sessions() == current
        os.kill(pid, 0)
        assert int(base.with_suffix(".pid").read_text()) == pid
        print("session PID", pid, "3 SHA-256 digests matched, terminals", len(current))
        print("PASS AC1", name, current[-1], text.strip(), flush=True)

        return base
    except (AssertionError, StopIteration, FileNotFoundError) as e:
        print("NOT PROVEN AC1", name, e, debug("text")[:950], flush=True)
        return False


def invoke(base, tool, **arguments):
    payload = {
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": tool, "arguments": arguments},
    }
    write(base.with_suffix(".in"), json.dumps(payload) + "\n").rename(base.with_suffix(".req"))
    reply = base.with_suffix(".reply")
    wait(reply.exists)
    result = json.loads(reply.read_text())["result"]
    reply.unlink()
    return result.get("structuredContent") or json.loads(result["content"][0]["text"])


def isolation(first, second):
    def load():
        r = invoke(first, "load_resources", skill_ids=[ids["skill"]])
        assert "load_id" in r, r
        return {"load_id": r["load_id"], "relative_path": "template.txt"}

    def expect(base, args, code):
        r = invoke(base, "read_resource", **args)
        assert r.get("code") == code and "document" not in r, r
        print("PASS AC3", code, flush=True)

    args = load()
    assert first != second
    expect(second, args, "FORBIDDEN")
    skill.write_text("changed")
    expect(first, args, "RESOURCE_CHANGED")
    args = load()
    assert invoke(first, "read_resource", **args)["document"] == ref.read_text()
    daemon = int(sys.argv[2])
    cmd = subprocess.check_output(["ps", "-p", str(daemon), "-o", "command="], text=True)
    assert str(binary / "muyad") in cmd and str(dev / "muyad.sock") in cmd
    os.kill(daemon, signal.SIGTERM)
    wait(lambda: subprocess.run(["ps", "-p", str(daemon)], stdout=subprocess.DEVNULL, check=False).returncode)
    proc = subprocess.Popen(
        [binary / "muyad", "--socket", dev / "muyad.sock", "--ptyd", dev / "ptyd.sock", "--broker"]
    )
    try:
        wait(lambda: len(call(op="list_terminals")["terminals"]) >= 2)
        wait(lambda: "load_id" in invoke(first, "load_resources", skill_ids=[ids["skill"]]))
        expect(first, args, "RESOURCE_NOT_FOUND")
    finally:
        proc.terminate()
        proc.wait(timeout=10)


# Deliver deterministic model turns over loopback. Only the actual CLIs may issue
# MCP calls and write result.txt. Derive both markers from the returned tool messages.
class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if raw[:1] != b"{":
            self.send_error(400)
            return
        data = json.loads(raw)
        tools = data.get("tools", [])
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()

        def send(event, **kw):
            self.wfile.write(
                ("event: " + event + "\ndata: " + json.dumps(dict(type=event, **kw)) + "\n\n").encode()
            )

        text = str(data.get("input", data.get("messages", [])))
        token = re.search("load_id[^a-z0-9]{1,20}([0-9a-f]{32})", text)
        markers = re.findall(r"(?:role|template)-marker-[a-z0-9]+", text)
        if not token:
            tool, args = "load_resources", {"profile_id": ids["agent"], "skill_ids": [ids["skill"]]}
        elif len(set(markers)) < 2:
            tool, args = "read_resource", {"load_id": token.group(1), "relative_path": "template.txt"}
        else:
            tool, args = (
                "Write",
                {
                    "file_path": str(home / "projects/claude/result.txt"),
                    "content": " ".join(dict.fromkeys(markers)),
                },
            )
        done = (
            not tools
            or "call_write" in text
            or "File created successfully" in text
            or text.count("call_load_resources") > 2
            or text.count("toolu_load_resources") > 2
        )
        if self.path.startswith("/v1/responses"):
            rid = "resp_" + tool
            send("response.created", response={"id": rid, "status": "in_progress", "output": []})
            if not done:
                item = {
                    "type": "function_call",
                    "name": tool,
                    "namespace": "mcp__muya_mcp",
                    "call_id": "call_" + tool,
                    "arguments": json.dumps(args),
                    "id": "fc_" + tool,
                }
                if tool == "Write":
                    item = {
                        "type": "function_call",
                        "name": "exec_command",
                        "call_id": "call_write",
                        "arguments": json.dumps({"cmd": "echo " + args["content"] + " > result.txt"}),
                        "id": "fc_write",
                    }
                send("response.output_item.added", output_index=0, item=item)
                send("response.output_item.done", output_index=0, item=item)
            send("response.completed", response={"id": rid, "status": "completed", "output": []})
        else:
            usage = {"input_tokens": 100, "output_tokens": 1}
            send(
                "message_start",
                message={
                    "id": "msg_" + tool,
                    "type": "message",
                    "role": "assistant",
                    "content": [],
                    "model": data.get("model"),
                    "stop_reason": None,
                    "usage": usage,
                },
            )
            if not done:
                name = "Write" if tool == "Write" else "mcp__muya-mcp__" + tool
                send(
                    "content_block_start",
                    index=0,
                    content_block={"type": "tool_use", "id": "toolu_" + tool, "name": name, "input": {}},
                )
                send(
                    "content_block_delta",
                    index=0,
                    delta={"type": "input_json_delta", "partial_json": json.dumps(args)},
                )
                send("content_block_stop", index=0)
            else:
                send("content_block_start", index=0, content_block={"type": "text", "text": ""})
                send("content_block_delta", index=0, delta={"type": "text_delta", "text": "Done."})
                send("content_block_stop", index=0)
            send("message_delta", delta={"stop_reason": "end_turn" if done else "tool_use"}, usage=usage)
            send("message_stop")


def local():
    http = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=http.serve_forever, daemon=True).start()
    url = "http://127.0.0.1:" + str(http.server_port)
    oc = {"mcp": {"muya-mcp": {"type": "local", "command": [str(dev / "opencode-tap")]}}}
    write(home / ".config/opencode/opencode.json", oc)
    write(
        home / ".codex/config.toml",
        f'''model_provider = "fixture"
model = "gpt-5.4"
approval_policy = "on-request"
sandbox_mode = "workspace-write"
[model_providers.fixture]
name = "Fixture"
base_url = "{url}/v1"
wire_api = "responses"
requires_openai_auth = false
[projects."{home}/projects/codex"]
trust_level = "trusted"
[mcp_servers.muya-mcp]
command="{dev}/codex-tap"
[mcp_servers.muya-mcp.tools.load_resources]
approval_mode="approve"
[mcp_servers.muya-mcp.tools.read_resource]
approval_mode="approve"
''',
    )
    c = json.loads((home / ".claude.json").read_text())
    c.update(
        hasCompletedOnboarding=True, projects={str(home / "projects/claude"): {"hasTrustDialogAccepted": True}}
    )
    write(home / ".claude.json", c)
    # A public placeholder for the loopback protocol fixture, no account or keys.
    write(
        home / ".zshenv",
        f"export ANTHROPIC_BASE_URL={url} ANTHROPIC_AUTH_TOKEN=local-fixture ENABLE_TOOL_SEARCH=false CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1\n",
    )
    write(
        home / ".claude/settings.json",
        {
            "env": {
                "ANTHROPIC_BASE_URL": url,
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
                "ENABLE_TOOL_SEARCH": "false",
            },
            "permissions": {
                "allow": [
                    "mcp__muya-mcp__load_resources",
                    "mcp__muya-mcp__read_resource",
                    "Write(./result.txt)",
                ]
            },
        },
    )


assert home.resolve() == Path.home().resolve() and dev.name.startswith("muya-dev.")
configure()
local()
subprocess.run(["app/run-dev.sh", "app"], check=True)
wait(lambda: debug("windowid").isdigit())
results = [run(name) for name in ["opencode", "codex", "claude"]]
if results[1] and results[2]:
    isolation(results[1], results[2])
sys.exit(0 if all(results) else 1)

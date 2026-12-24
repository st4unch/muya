#!/usr/bin/env python3
"""Exercise resource discovery through the real MCP sidecar and broker in a private home."""
import json
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import time


def main(bin_dir):
    with tempfile.TemporaryDirectory(prefix="muya-res-", dir="/tmp") as tmp:
        verify(Path(tmp).resolve(), bin_dir.resolve())


def verify(directory, bin_dir):
    home = directory / "home"
    processes = []
    checks = 0

    def check(condition, message):
        nonlocal checks
        assert condition, message
        checks += 1
        print(f"PASS {message}")

    def write(relative, value):
        path = home / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(value if isinstance(value, str) else json.dumps(value), encoding="utf-8")
        return path

    def start(binary, *args):
        proc = subprocess.Popen([bin_dir / binary, *args], env=env, stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, stderr=log, text=True)
        processes.append(proc)
        return proc

    def wait_for_socket(name, process):
        deadline = time.monotonic() + 10
        while not (directory / name).is_socket():
            assert process.poll() is None and time.monotonic() < deadline, f"missing {name}"
            time.sleep(.05)

    def rpc(method, params):
        nonlocal next_id
        next_id += 1
        sidecar.stdin.write(json.dumps({"jsonrpc": "2.0", "id": next_id,
                                       "method": method, "params": params}) + "\n")
        sidecar.stdin.flush()
        assert select.select([sidecar.stdout], [], [], 10)[0], f"timeout calling {method}"
        reply = json.loads(sidecar.stdout.readline())
        assert "result" in reply, reply
        return reply["result"]

    def call(name, **arguments):
        return rpc("tools/call", {"name": name, "arguments": arguments})

    def data(result):
        assert not result.get("isError"), result
        return result["structuredContent"]

    write(".claude/muya-app.json", {"mcpReplyFormat": "json"})
    skill = write(".claude/skills/spec-first-feature/SKILL.md",
                  "---\ndescription: Draft product requirements documents with acceptance criteria\n---\n# Fixture plan\n")
    write(".agents/skills/product-requirements/SKILL.md",
          "---\ndescription: A second skill for product requirements\n---\n# Other fixture\n")
    write(".claude/agents/checker.md", "---\nname: checker\ndescription: Review a change\n---\n# Review steps\n")
    write(".codex/agents/codex-checker.toml",
          'developer_instructions = "Check the regression"\nmodel = "fixture-hidden-setting"\n')
    marker = directory / "hook-ran"
    hook = {"type": "command", "command": f"touch {marker}; printf 'fixture-inline-value'"}
    write(".claude/settings.json", {"hooks": {"Stop": [{"hooks": [hook]}]}})
    plugin = write(".claude/plugins/cache/store/suite/1/.claude-plugin/plugin.json", {"name": "suite"})
    write(".claude/plugins/cache/store/suite/1/skills/reference/SKILL.md", "# Plugin fixture\n")
    write(".claude/plugins/installed_plugins.json",
          {"version": 2, "plugins": {"suite@store": [{"scope": "user", "installPath": str(plugin.parents[1])}]}})
    env = {
        "HOME": str(home), "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
        "MUYA_SSH_BROKER_SOCK": str(directory / "broker.sock"),
        "MUYA_PTYD_EXIT_WITH_PARENT": "1",
    }
    next_id = 0
    with (directory / "daemon.log").open("w+") as log:
        try:
            ptyd = start("muya-ptyd", "--socket", directory / "pty.sock")
            wait_for_socket("pty.sock", ptyd)
            daemon = start("muyad", "--socket", directory / "app.sock", "--ptyd",
                           directory / "pty.sock", "--broker")
            wait_for_socket("broker.sock", daemon)
            sidecar = start("muya-ssh-mcp")
            rpc("initialize", {"protocolVersion": "2025-11-25"})
            names = [tool["name"] for tool in rpc("tools/list", {})["tools"]]
            check(len(names) == 61 and {"search_resources", "read_resource", "load_resources"} <= set(names), "61 full tools include resource discovery")

            deadline = time.monotonic() + 15
            while True:
                result = call("search_resources")
                if not result.get("isError"):
                    break
                assert "scanning" in json.dumps(result) and time.monotonic() < deadline, result
                time.sleep(.1)
            listing = data(result)
            check({row["kind"] for row in listing["items"]} == {"agent", "skill", "hook", "plugin"}, "all four resource kinds are listed")

            result = data(call("search_resources", query="product requirements", kind="skill", provider="claude"))
            selected = result["items"][0]
            outside = call("load_resources", skill_ids=[selected["id"]])
            check(outside.get("isError") and outside["structuredContent"]["code"] == "UNVERIFIED_CALLER",
                  "outside MCP client can search but cannot load")
            check(result["total"] == 1 and selected["name"] == "spec-first-feature", "description search and combined filters find the Claude skill")
            result = data(call("search_resources", query="product-requirements", kind="skill", limit=1))
            check(result["items"][0]["name"] == "product-requirements" and result["nextOffset"] == 1, "exact names rank first and expose a next page")
            next_page = data(call("search_resources", query="product-requirements", kind="skill", limit=1, offset=1))
            check(next_page["items"][0]["id"] == selected["id"] and next_page["nextOffset"] is None, "second page is stable")
            document = data(call("read_resource", id=selected["id"]))["resource"]
            check(document["document"].endswith("# Fixture plan\n") and document["documentPath"] == str(skill), "read returns skill Markdown and the file for relative references")

            rows = {row["kind"]: row for row in listing["items"] if row["kind"] != "skill" and row["provider"] == "claude"}
            agent = data(call("read_resource", id=rows["agent"]["id"]))["resource"]
            check(agent["document"].endswith("# Review steps\n"), "read returns agent instructions")
            result = data(call("search_resources", kind="agent", provider="codex"))
            codex = data(call("read_resource", id=result["items"][0]["id"]))["resource"]
            check(codex["document"] == "Check the regression" and "fixture-hidden-setting" not in json.dumps(codex), "read exposes Codex instructions without raw config")
            hook = data(call("read_resource", id=rows["hook"]["id"]))["resource"]
            check(hook["event"] == "Stop" and hook["handlerType"] == "command"
                  and "fixture-inline-value" not in json.dumps(hook) and not marker.exists(), "read describes hooks without returning or running their command")
            plugin = data(call("read_resource", id=rows["plugin"]["id"]))["resource"]
            check(any(row["name"] == "reference" for row in plugin["components"]), "read shows the plugin's installed skill")
            check(call("read_resource", id="/etc/passwd").get("isError"), "read refuses a path in place of an inventory ID")
            other = write("outside/SKILL.md", "external fixture")
            skill.unlink()
            skill.symlink_to(other)
            result = call("read_resource", id=selected["id"])
            check(result.get("isError") and "external fixture" not in json.dumps(result), "a symlink planted after the scan cannot provide the document")

            write(".claude/muya-app.json", {"mcpToolMode": "compact", "mcpReplyFormat": "json"})
            check(len(rpc("tools/list", {})["tools"]) == 9, "compact mode keeps nine tools")
            found = data(call("search_tools", query="search local agents skills hooks plugins"))
            check("muya.search_resources" in json.dumps(found), "compact mode can discover search_resources")
            found = data(call("search_tools", query="read installed resource skill instructions"))
            check("muya.read_resource" in json.dumps(found), "compact mode can discover read_resource")
            routed = data(call("run_tool", id="muya.search_resources", arguments={"kind": "plugin"}))
            check(routed["items"][0]["id"] == rows["plugin"]["id"], "compact mode can run resource searches")
            routed = data(call("run_tool", id="muya.read_resource", arguments={"id": rows["agent"]["id"]}))
            check(routed["resource"] == agent, "compact mode can read the same resource")
            write("Library/Application Support/MuyaNative/prefs.json", {"resourcesInventory": False})
            for tool in ("search_resources", "read_resource"):
                result = call(tool, **({"id": rows["agent"]["id"]} if tool == "read_resource" else {}))
                check(result.get("isError") and "disabled" in json.dumps(result), f"{tool} respects disabled Inventory")
        except Exception:
            log.seek(0)
            print(log.read()[-5000:], file=sys.stderr)
            raise
        finally:
            for process in reversed(processes):
                if process.poll() is None:
                    process.terminate()
                    try:
                        process.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
    print(f"RESULT: {checks} PASS")


if __name__ == "__main__":
    main(Path(sys.argv[1]))

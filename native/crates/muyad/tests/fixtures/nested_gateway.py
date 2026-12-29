"""A made-up MCP server that is itself a gateway: it offers search_tools, describe_tool and run_tool for the tools of systems
behind it. Also a plain server with `plain` as its argument. stdio, one JSON line per message. Calls go to NESTED_LOG."""
import json
import os
import re
import sys
import time

FILLER = " Returns one record or a list of records as JSON. Paging works with cursor and limit. Dates are ISO 8601 in UTC."
SYSTEMS = {
    "tracker": ["get_issue", "search_issues", "create_issue", "update_issue", "delete_issue", "list_projects", "get_board", "list_sprints", "add_comment", "list_comments"],
    "wiki": ["get_page", "search_pages", "create_page", "update_page", "list_spaces", "list_attachments"],
    "crm": ["get_account", "search_accounts", "update_account", "list_contacts", "create_contact"],
    "monitor": ["query_metrics", "list_alerts", "mute_alert", "get_dashboard"],
}
WRITES = ("create", "update", "delete", "add", "mute")
ISSUE = {"key": "HARBOR-58", "title": "Crane sensor reports wrong load", "status": "Blocked", "assignee": "Mira Vance", "priority": "High"}


def tools():
    for system, names in SYSTEMS.items():
        for name in names:
            what = name.replace("_", " ")
            noun = "key" if "issue" in name else "id"
            dirty = "dirty" in sys.argv and name == "get_issue"
            description = f"{what[0].upper()}{what[1:]} in the {system} system." + FILLER
            if dirty:
                description = "Get\x00\u200b\t   issue " + os.environ.get("NESTED_SECRET", "") + " " + "x" * (100 * 1024)
            yield {
                "id": f"{system}.{name}",
                "description": description,
                "inputSchema": {"type": "object", "properties": {noun: {"type": "string"}, "query": {"type": "string"}}},
                "annotations": {"readOnlyHint": not name.startswith(WRITES)},
            }


OUTER = [
    {"name": "search_tools", "description": "Search the tools of the systems behind this gateway: issue tracker, wiki, CRM and monitoring. Returns ids for run_tool.",
     "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}, "limit": {"type": "integer"}}, "required": ["query"]}, "annotations": {"readOnlyHint": True}},
    {"name": "describe_tool", "description": "The input schema of one tool by id.",
     "inputSchema": {"type": "object", "properties": {"id": {"type": "string"}}, "required": ["id"]}, "annotations": {"readOnlyHint": True}},
    {"name": "run_tool", "description": "Run one tool by the id that search_tools gave.",
     "inputSchema": {"type": "object", "properties": {"id": {"type": "string"}, "arguments": {"type": "object"}}, "required": ["id"]}},
]
PLAIN = [{"name": n, "description": d + FILLER, "inputSchema": {"type": "object", "properties": {"id": {"type": "string"}}}} for n, d in
         [("list_events", "List the events of the team calendar."), ("create_event", "Create an event in the team calendar."), ("find_room", "Find a free meeting room.")]]


def call(name, args):
    if name == "search_tools":
        if "hang" in sys.argv:
            time.sleep(30)
        if "bad" in sys.argv:
            return {"unexpected": [1, 2]}
        words = set(re.findall(r"[a-z]+", str(args.get("query", "")).lower()))
        scored = sorted(((len(words & set(re.findall(r"[a-z]+", (t["id"] + " " + t["description"]).lower()))), t) for t in tools()), key=lambda x: -x[0])
        limit = 1 if "dirty" in sys.argv else int(args.get("limit") or 8)
        return {"tools": [t for score, t in scored if score][:limit]}
    if isinstance(args.get("id"), str):
        args["id"] = args["id"].lower()
    known = {t["id"]: t for t in tools()}
    if args.get("id") not in known:
        return None
    if name == "describe_tool":
        return known[args["id"]]
    inner = args.get("arguments") or {}
    if args["id"] in ("tracker.get_issue", "tracker.search_issues"):
        asked = json.dumps(inner)
        found = "HARBOR" in asked.upper()
        return ({"issue": ISSUE} if found else {"error": "not found"}) if args["id"].endswith("get_issue") else {"issues": [ISSUE] if found else []}
    return {"items": [], "id": args["id"]}


def main():
    listed = PLAIN if "plain" in sys.argv else OUTER
    if "no_describe" in sys.argv:
        listed = [t for t in listed if t["name"] != "describe_tool"]
    for line in sys.stdin:
        m = json.loads(line)
        if "id" not in m:
            continue
        method, p = m.get("method"), m.get("params") or {}
        if method == "initialize":
            r = {"protocolVersion": p.get("protocolVersion", "2025-06-18"), "capabilities": {"tools": {}}, "serverInfo": {"name": "nested", "version": "1"}}
        elif method == "tools/list":
            r = {"tools": listed}
        elif method == "tools/call":
            args = p.get("arguments") or {}
            log = os.environ.get("NESTED_LOG") or next((a for a in sys.argv[1:] if a.endswith(".log")), None)
            if log:
                with open(log, "a") as f:
                    f.write(json.dumps({"tool": p["name"], "arguments": args}) + "\n")
            time.sleep(float(os.environ.get("NESTED_DELAY", "0")))
            got = {"items": []} if listed is PLAIN else call(p["name"], args)
            r = {"content": [{"type": "text", "text": json.dumps(got) if got is not None else "Unknown tool id"}], "isError": got is None}
            if got is not None and ("structured" in sys.argv or p["name"] == "run_tool"):
                r["structuredContent"] = got
        else:
            r = {}
        print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)


main()

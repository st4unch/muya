#!/usr/bin/env python3
"""The test model server of the ignored tests with the real Pi. Loopback only; the first line of output is its port.

A user message `TOOL <name> <json>` becomes that tool call, `TOOLS [{"name", "input"}, ...]` a batch of them; with
"times" the input's "content" is repeated. Tool results come back as `tool said: ...`, joined by ` | `. Anything else is repeated, with the number of user messages and the tools the agent has.
"""
import http.server, json


def text(content):
    return content if isinstance(content, str) else "".join("<image>" if p.get("type") == "image_url" else p.get("text", "") for p in content or [])


def answer(body):
    messages = body["messages"]
    # A picture in a tool result follows as a user message of its own.
    while len(messages) > 1 and messages[-2]["role"] == "tool" and "<image>" in text(messages[-1]["content"]):
        messages[-2]["content"] = text(messages[-2]["content"]) + text(messages.pop()["content"])
    if messages[-1]["role"] == "tool":
        said = []
        while messages[-1]["role"] == "tool":
            said.insert(0, text(messages.pop()["content"]))
        return {"content": "tool said: " + " | ".join(said)}
    users = [text(m["content"]) for m in messages if m["role"] == "user"]
    word, _, rest = users[-1].partition(" ")
    if word == "TOOL":
        name, _, given = rest.partition(" ")
        calls = [(name, given)]
    elif word == "TOOLS":
        calls = json.loads(rest)
        for c in calls:
            if "times" in c:
                c["input"]["content"] *= c["times"]
        calls = [(c["name"], json.dumps(c["input"])) for c in calls]
    else:
        tools = sorted(t["function"]["name"] for t in body.get("tools", []))
        return {"content": f"{users[-1]} users={len(users)} tools={','.join(tools)}"}
    return {"tool_calls": [{"index": i, "id": f"c{len(messages)}-{i}", "type": "function", "function": {"name": n, "arguments": a}} for i, (n, a) in enumerate(calls)]}


class Model(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        delta = answer(json.loads(self.rfile.read(int(self.headers["content-length"]))))
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        reason = "tool_calls" if "tool_calls" in delta else "stop"
        usage = {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        for d, f in (({"role": "assistant", **delta}, None), ({}, reason)):
            chunk = {"id": "x", "object": "chat.completion.chunk", "created": 0, "model": "m1", "choices": [{"index": 0, "delta": d, "finish_reason": f}], "usage": usage if f else None}
            self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")

    def log_message(self, *_):
        pass


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
print(server.server_address[1], flush=True)
server.serve_forever()

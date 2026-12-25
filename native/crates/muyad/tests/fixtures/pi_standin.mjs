// The stand-in Pi (docs/prd-agent-model-providers.md §11.1), copied to the place of Pi's cli.js. `direct` and `CHILD` send `path` unchanged; `RAW` without `direct` puts it behind the model's base address.
import { exec, execFile } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { request } from "node:http";
import { basename, dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath, pathToFileURL } from "node:url";

const me = fileURLToPath(import.meta.url);
const here = dirname(me);

function beside(name) {
	try {
		return JSON.parse(readFileSync(join(here, name), "utf8"));
	} catch {
		return {};
	}
}

function note(word, kind, more = {}) {
	appendFileSync(join(here, "standin.log"), `${JSON.stringify({ t: Date.now(), word, kind, ...more })}\n`);
}

function padded(spec) {
	const text = typeof spec.body === "string" || spec.body === undefined ? spec.body : JSON.stringify(spec.body);
	return spec.bodyBytes ? (text ?? "") + " ".repeat(Math.max(0, spec.bodyBytes - Buffer.byteLength(text ?? ""))) : text;
}

/** Straight to the socket, past `fetch`: the path is written as it is given. */
function direct(spec, signal) {
	return new Promise((resolve) => {
		const closed = () => resolve({ status: "closed", headers: {}, text: "" });
		const req = request({ socketPath: process.env.MUYA_MODEL_SOCKET, method: spec.method ?? "POST", path: spec.path, headers: spec.headers ?? {}, agent: false, signal });
		req.on("error", closed);
		req.on("response", (res) => {
			let text = "";
			res.setEncoding("utf8");
			res.on("data", (d) => (text += d));
			res.on("error", closed);
			res.on("end", () => resolve({ status: res.statusCode, headers: res.headers, text }));
		});
		req.end(padded(spec));
	});
}

async function viaFetch(base, spec, signal) {
	try {
		const res = await fetch(base + spec.path, { method: spec.method ?? "POST", headers: spec.headers, body: padded(spec), signal });
		return { status: res.status, headers: Object.fromEntries(res.headers), text: await res.text() };
	} catch {
		return { status: "closed", headers: {}, text: "" };
	}
}

/** All at once; the answers in the order they arrived. */
async function many(word, spec, one) {
	const answers = [];
	await Promise.all(
		Array.from({ length: spec.times ?? 1 }, async () => {
			const a = await one();
			note(word, "done", { status: a.status, headers: a.headers });
			answers.push(a);
		}),
	);
	return answers;
}

const said = (answers) =>
	answers.every((a) => a.status === "closed") ? "closed" : `${answers.map((a) => `status=${a.status}`).join(" ")} ${answers.at(-1).text.slice(0, 300)}`;

// The process `CHILD` starts: the same requests, from another process than Pi.
if (process.argv[2] === "--standin-child") {
	const spec = JSON.parse(process.argv[3]);
	const answers = [];
	await Promise.all(Array.from({ length: spec.times ?? 1 }, async () => answers.push(await direct(spec))));
	process.stdout.write(JSON.stringify(answers));
} else {
	await main();
}

async function main() {
	const args = process.argv.slice(2);
	const values = (flag) => args.flatMap((a, i) => (a === flag ? [args[i + 1]] : []));
	const nothing = { on() {}, registerTool() {} };
	for (const file of values("--extension").filter((f) => basename(f) === "model_fetch.js")) {
		(await import(pathToFileURL(file))).default(nothing);
	}

	const named = values("--model")[0] ?? "";
	const slash = named.indexOf("/");
	const provider = named.slice(0, slash);
	const id = named.slice(slash + 1);
	let entry = {};
	try {
		entry = JSON.parse(readFileSync(join(process.env.PI_CODING_AGENT_DIR, "models.json"), "utf8")).providers[provider] ?? {};
	} catch {}
	const model = { provider, id, api: entry.api, baseUrl: entry.baseUrl };
	const key = process.env.MUYA_MODEL_RUN ?? "x";

	// One line per start, apart from the request log: what this process was started with, names of the environment only.
	appendFileSync(join(here, "starts.log"), `${JSON.stringify({ pid: process.pid, argv: args, node: process.execArgv, env: Object.keys(process.env).sort() })}\n`);

	const out = (line) => process.stdout.write(`${JSON.stringify(line)}\n`);
	const running = new Set();
	out({ type: "extension_ui_request", id: "g", method: "setStatus", statusKey: "muya-gate", statusText: "ready" });

	const lines = createInterface({ input: process.stdin });
	lines.on("close", () => {
		const { linger } = beside("standin.json");
		if (!linger) process.exit(0);
		// A process that outlives its daemon and keeps calling.
		setInterval(async () => note("LINGER", "done", { status: (await direct(linger)).status }), 100);
	});
	lines.on("line", async (line) => {
		const got = JSON.parse(line);
		if (got.type === "get_state") {
			const file = beside("standin.json");
			if (file.state !== "silent") out({ id: got.id, type: "response", command: "get_state", success: true, data: { model: { ...model, ...file.model } } });
		} else if (got.type === "abort") {
			for (const stop of running) stop.abort();
		} else if (got.type === "clear_queue") {
			out({ type: "queue_update", steering: [], followUp: [] });
		} else if (got.type === "prompt") {
			out({ id: got.id, type: "response", command: "prompt", success: true, data: { disposition: "started" } });
			out({ type: "agent_start" });
			const stop = new AbortController();
			running.add(stop);
			const text = await act(got.message, stop).catch((e) => String(e?.message ?? e));
			out({ type: "message_end", message: { role: "assistant", content: [{ type: "text", text }], stopReason: stop.signal.aborted ? "aborted" : "stop", usage: {} } });
			out({ type: "agent_settled", aborted: stop.signal.aborted });
		}
	});

	async function act(message, stop) {
		const space = message.indexOf(" ");
		const word = space < 0 ? message : message.slice(0, space);
		const rest = space < 0 ? "" : message.slice(space + 1);
		const base = model.baseUrl;
		if (word === "RAW") {
			const spec = JSON.parse(rest);
			return said(await many(word, spec, () => (spec.direct ? direct(spec, stop.signal) : viaFetch(base, spec, stop.signal))));
		}
		if (word === "CHILD") {
			const printed = await new Promise((resolve) => execFile(process.execPath, [me, "--standin-child", rest], (_e, o) => resolve(o)));
			const answers = JSON.parse(printed || "[]");
			for (const a of answers) note(word, "done", { status: a.status, headers: a.headers });
			return answers.length ? said(answers) : "closed";
		}
		if (word === "ENV") return process.env[rest] === undefined ? "not set" : "set";
		if (word === "READ") return read(Number(rest), stop);
		return talk(word, message, stop);
	}

	/** The request of the provider's format that carries this conversation. */
	function ask(turns, signal) {
		const schema = { type: "object", properties: { command: { type: "string" } }, required: ["command"] };
		const tool = { name: "bash", description: "Runs a shell command.", parameters: schema };
		const [path, body] = {
			"openai-completions": () => ["/chat/completions", { model: id, stream: true, messages: turns, tools: [{ type: "function", function: tool }] }],
			"openai-responses": () => ["/responses", { model: id, stream: true, input: turns, tools: [{ type: "function", ...tool }] }],
			"anthropic-messages": () => ["/v1/messages", { model: id, stream: true, max_tokens: 1024, messages: turns, tools: [{ name: tool.name, description: tool.description, input_schema: schema }] }],
		}[model.api]();
		const auth = model.api === "anthropic-messages" ? { "x-api-key": key, "anthropic-version": "2023-06-01" } : { authorization: `Bearer ${key}` };
		return fetch(model.baseUrl + path, { method: "POST", headers: { "content-type": "application/json", accept: "text/event-stream", ...auth }, body: JSON.stringify(body), signal });
	}

	async function sentence(res) {
		const text = await res.text();
		try {
			return JSON.parse(text).error.message;
		} catch {
			return text.slice(0, 300);
		}
	}

	async function read(n, stop) {
		const res = await ask([{ role: "user", content: "READ" }], stop.signal);
		if (res.status !== 200) return sentence(res);
		note("READ", "first-byte", { status: res.status });
		const reader = res.body.getReader();
		for (let got = 0; got < n; ) {
			const { value, done } = await reader.read();
			if (done) break;
			got += value.length;
		}
		// Kept alive and unread until `abort`, which fails it, or the end of the process.
		stop.reader = reader;
		return "paused";
	}

	/** The text and the tool calls of one streamed answer. */
	function collect(events) {
		let text = "";
		const calls = new Map();
		for (const e of events) {
			if (model.api === "openai-completions") {
				const d = e.choices?.[0]?.delta ?? {};
				text += d.content ?? "";
				for (const c of d.tool_calls ?? []) {
					const at = calls.get(c.index) ?? { id: "", name: "", arguments: "" };
					calls.set(c.index, { id: c.id ?? at.id, name: c.function?.name ?? at.name, arguments: at.arguments + (c.function?.arguments ?? "") });
				}
			} else if (model.api === "openai-responses") {
				if (e.type === "response.output_text.delta") text += e.delta;
				if (e.type === "response.output_item.done" && e.item.type === "function_call") calls.set(e.output_index, { id: e.item.call_id, name: e.item.name, arguments: e.item.arguments });
			} else {
				if (e.type === "content_block_start" && e.content_block.type === "tool_use") calls.set(e.index, { id: e.content_block.id, name: e.content_block.name, arguments: "" });
				if (e.delta?.type === "text_delta") text += e.delta.text;
				if (e.delta?.type === "input_json_delta") calls.get(e.index).arguments += e.delta.partial_json;
			}
		}
		return { text, calls: [...calls.values()] };
	}

	/** The turns that hand the results of the calls back. */
	function results(text, calls, outputs) {
		if (model.api === "openai-completions") {
			const tool_calls = calls.map((c) => ({ id: c.id, type: "function", function: { name: c.name, arguments: c.arguments } }));
			return [{ role: "assistant", content: text, tool_calls }, ...calls.map((c, i) => ({ role: "tool", tool_call_id: c.id, content: outputs[i] }))];
		}
		if (model.api === "openai-responses") {
			return [
				...calls.map((c) => ({ type: "function_call", call_id: c.id, name: c.name, arguments: c.arguments })),
				...calls.map((c, i) => ({ type: "function_call_output", call_id: c.id, output: outputs[i] })),
			];
		}
		return [
			{ role: "assistant", content: calls.map((c) => ({ type: "tool_use", id: c.id, name: c.name, input: JSON.parse(c.arguments || "{}") })) },
			{ role: "user", content: calls.map((c, i) => ({ type: "tool_result", tool_use_id: c.id, content: outputs[i] })) },
		];
	}

	async function talk(word, message, stop) {
		const turns = [{ role: "user", content: message }];
		let text = "";
		// The answer, and up to 3 rounds of commands.
		for (let round = 0; round <= 3; round++) {
			const res = await ask(turns, stop.signal);
			const headers = Object.fromEntries(res.headers);
			if (res.status !== 200) {
				note(word, "done", { status: res.status, headers });
				return sentence(res);
			}
			const events = [];
			let buffer = "";
			let first = true;
			for await (const chunk of res.body.pipeThrough(new TextDecoderStream())) {
				if (first) note(word, "first-byte", { status: res.status });
				first = false;
				buffer += chunk;
				const whole = buffer.split("\n");
				buffer = whole.pop();
				for (const l of whole) if (l.startsWith("data: {")) events.push(JSON.parse(l.slice(6)));
			}
			note(word, "done", { status: res.status, headers });
			const answer = collect(events);
			text = answer.text;
			if (!answer.calls.length || round === 3) break;
			const outputs = [];
			for (const c of answer.calls) {
				const { command } = JSON.parse(c.arguments || "{}");
				outputs.push(await new Promise((resolve) => exec(command ?? "false", { signal: stop.signal }, (_e, o, e) => resolve(o + e))));
			}
			turns.push(...results(text, answer.calls, outputs));
		}
		return text;
	}
}

// Leads Pi's requests for a custom model through Muya's model socket (docs/prd-agent-model-providers.md §7.3).
// Only Node's own modules. Loading it replaces `fetch`; `.invalid` never resolves, so without this nothing leaves the Mac.
import { request } from "node:http";
import { Readable } from "node:stream";

const HOST = "muya.invalid";
const socketPath = process.env.MUYA_MODEL_SOCKET;

if (socketPath) {
	const before = globalThis.fetch;
	globalThis.fetch = async (input, init) => {
		const given = typeof input === "string" || input instanceof URL ? undefined : input;
		const url = URL.parse(given ? given.url : input);
		return url?.host === HOST ? send(url, given, init) : before(input, init);
	};
}

async function send(url, given, init) {
	const signal = init?.signal ?? given?.signal;
	signal?.throwIfAborted();
	// Every kind of body (text, bytes, a stream) as bytes, so that Node sets its length.
	const raw = init?.body ?? given?.body;
	const body = raw == null ? undefined : Buffer.from(await new Response(raw, { duplex: "half" }).arrayBuffer());
	const method = init?.method ?? given?.method ?? "GET";
	const headers = Object.fromEntries(new Headers(init?.headers ?? given?.headers));
	return new Promise((resolve, reject) => {
		// A connection of its own: no reuse, and no HTTP proxy of the environment.
		const req = request({ socketPath, method, path: url.pathname + url.search, headers, signal: signal ?? undefined, agent: false });
		req.on("error", reject);
		req.on("response", (res) => {
			const answer = new Headers();
			for (let i = 0; i < res.rawHeaders.length; i += 2) answer.append(res.rawHeaders[i], res.rawHeaders[i + 1]);
			const empty = [204, 205, 304].includes(res.statusCode);
			if (empty) res.resume();
			resolve(new Response(empty ? null : Readable.toWeb(res), { status: res.statusCode, headers: answer }));
		});
		req.end(body);
	});
}

export default function () {}

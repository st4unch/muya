// Muya's permission gate for Pi (docs/prd-background-agents.md, AC9 and rule 6). Pi itself never asks.
// MUYA_PERMISSION: "auto" = file tools and shell commands run in the macOS sandbox MUYA_SANDBOX; a command that needs more is a
// question. "bypass" = everything is allowed. Anything else = reading inside the folder is free and every other tool call
// waits for the operator.
// An error in here blocks the call.
import { spawn } from "node:child_process";
import { accessSync, constants, existsSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { basename, delimiter, dirname, join, resolve, sep } from "node:path";
import * as pi from "@earendil-works/pi-coding-agent";

const READS = new Set(["read", "ls", "grep", "find"]);
const WRITES = new Set(["edit", "write"]);
const SEARCHES = { grep: "rg", find: "fd" };
const { MUYA_PERMISSION: mode, MUYA_SANDBOX: profile, MUYA_SANDBOX_TMP: tmp, PI_CODING_AGENT_DIR: own } = process.env;
const search = tmp && join(dirname(tmp), "search");

/** `path` with its links followed; the part that does not exist yet stays as written. */
function real(path) {
  try {
    return realpathSync(path);
  } catch {
    const up = dirname(path);
    return up === path ? path : join(real(up), basename(path));
  }
}

function inside(path, cwd) {
  if (path === undefined || path === "") return true;
  // Spellings Pi expands by itself are not judged here: they are asked about, or refused.
  if (typeof path !== "string" || /^[~@]|^file:|\\/.test(path)) return false;
  const root = real(cwd), target = real(resolve(cwd, path));
  return target === root || target.startsWith(root.endsWith(sep) ? root : root + sep);
}

/** What each file operation does, as a shell command: the path is `$1`. */
const KIND = 'stat -L -f %HT -- "$1"';
const DENIED = '{ echo "Permission denied" >&2; exit 1; }';
const FILE = '[ ! -d "$1" ] || { echo "Is a directory" >&2; exit 1; }; ';
const RUN = {
  kind: KIND,
  readable: `${KIND} >/dev/null || exit; [ -r "$1" ] || ${DENIED}`,
  changeable: `${KIND} >/dev/null || exit; [ -r "$1" ] && [ -w "$1" ] || ${DENIED}`,
  head: `${FILE}exec head -c 4100 < "$1"`,
  // Up to the size it has now: a file that something still writes to would never end.
  read: `${FILE}n=$(stat -L -f %z -- "$1") || exit; [ "$n" -gt 0 ] || exec cat < "$1"; exec head -c "$n" < "$1"`,
  write: 'cat > "$1"',
  mkdir: '[ -d "$1" ] || exec mkdir -p -- "$1"',
  // "d" or "f" and the name, each entry ended by a zero byte. Links that lead nowhere are left out.
  list: `cd -- "$1" || exit; [ -r . ] || ${DENIED}; shopt -s dotglob nullglob; for f in *; do if [ -d "$f" ]; then printf 'd%s\\0' "$f"; elif [ -e "$f" ]; then printf 'f%s\\0' "$f"; fi; done`,
};
const CODES = { "No such file or directory": "ENOENT", "Not a directory": "ENOTDIR", "Is a directory": "EISDIR", "Operation not permitted": "EPERM", "Permission denied": "EACCES" };

/** One file operation, in the sandbox of the shell commands, so a path that changes after `refusal` leads nowhere new. */
async function* boxed(what, path, { signal, input } = {}) {
  const child = spawn("/usr/bin/sandbox-exec", ["-p", profile, "/bin/bash", "-c", RUN[what], "muya", path], { cwd: "/", env: { PATH: "/usr/bin:/bin", LC_ALL: "C" } });
  const ended = new Promise((done) => child.on("error", done).on("close", done));
  let said = "";
  child.stderr.on("data", (d) => (said = (said + d).slice(-4000)));
  // It may end before it has read everything; its exit code tells.
  child.stdin.on("error", () => {}).end(input);
  const stop = () => child.kill("SIGKILL");
  signal?.addEventListener("abort", stop, { once: true });
  if (signal?.aborted) stop();
  try {
    yield* child.stdout;
    const code = await ended;
    if (signal?.aborted) throw new Error("Operation aborted");
    if (code === 0) return;
    const why = said.trim().split("\n").pop() || `ended with ${code}`;
    const known = Object.keys(CODES).find((t) => why.endsWith(t));
    throw Object.assign(new Error(known ? `${CODES[known]}: ${known.toLowerCase()}, '${path}'` : why), known && { code: CODES[known] });
  } finally {
    signal?.removeEventListener("abort", stop);
    stop();
  }
}

async function all(what, path, options) {
  const parts = [];
  for await (const part of boxed(what, path, options)) parts.push(part);
  return Buffer.concat(parts);
}

/** Pi's own check for images, which wants a file: the first bytes, in Muya's folder that no command can reach. */
async function imageType(path, signal) {
  const head = await all("head", path, { signal });
  const dir = mkdtempSync(join(dirname(tmp), "look-"));
  try {
    writeFileSync(join(dir, "head"), head);
    return await pi.detectSupportedImageMimeTypeFromFile(join(dir, "head"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/** The `operations` of Pi's file tools for one call. A write is not cut short: Pi waits for it before the next one. */
const OPERATIONS = {
  read: (signal) => ({
    access: (p) => all("readable", p, { signal }),
    readFile: (p) => all("read", p, { signal }),
    createReadStream: (p) => boxed("read", p, { signal }),
    detectImageMimeType: (p) => imageType(p, signal),
  }),
  edit: (signal) => ({
    access: (p) => all("changeable", p, { signal }),
    readFile: (p) => all("read", p, { signal }),
    writeFile: (p, content) => all("write", p, { input: content }),
  }),
  write: () => ({ mkdir: (p) => all("mkdir", p), writeFile: (p, content) => all("write", p, { input: content }) }),
  ls: (signal) => {
    // Pi asks for every entry by itself; all answers come with the list.
    const kinds = new Map();
    return {
      exists: (p) => folder(p, signal).then((is) => !!kinds.set(p, is), () => false),
      stat: async (p) => {
        if (!kinds.has(p)) throw new Error("gone");
        return { isDirectory: () => kinds.get(p) };
      },
      readdir: async (p) => {
        const entries = (await all("list", p, { signal })).toString().split("\0").slice(0, -1);
        return entries.map((e) => (kinds.set(join(p, e.slice(1)), e[0] === "d"), e.slice(1)));
      },
    };
  },
  // The search itself is `rg`, which pi/search.sh puts in the sandbox; the same for `fd`, and `find` needs no operations.
  grep: (signal) => ({ isDirectory: (p) => folder(p, signal) }),
};
const folder = async (path, signal) => (await all("kind", path, { signal })).toString().trim() === "Directory";

/** One of Pi's file tools, unchanged except for where its operations run. */
function contained(create, operations, cwd) {
  const tool = create(cwd);
  return { ...tool, execute: (id, input, signal, update, ctx) => create(cwd, { operations: operations(signal) }).execute(id, input, signal, update, ctx) };
}

const quote = (s) => `'${s.replaceAll("'", `'\\''`)}'`;

/** `env` without the folder of pi/search.sh: a command finds the real programs. */
const plain = (env) => ({ ...env, PATH: (env.PATH ?? "").split(delimiter).filter((d) => d !== search).join(delimiter) });

/** The shell tool, with every command inside the sandbox. */
function sandboxed(cwd) {
  return pi.createBashTool(cwd, {
    exposeSessionEnvironment: false,
    spawnHook: ({ command, cwd, env }) => {
      const { MUYA_SANDBOX, MUYA_SANDBOX_TMP, ...rest } = plain(env);
      return { command: `exec /usr/bin/sandbox-exec -p ${quote(profile)} /bin/bash -c ${quote(command)}`, cwd, env: { ...rest, TMPDIR: tmp } };
    },
  });
}

/** The same without the sandbox. Every use of it is a question. */
function outside(cwd) {
  const tool = pi.createBashTool(cwd, { exposeSessionEnvironment: false, spawnHook: (c) => ({ ...c, env: plain(c.env) }) });
  return {
    ...tool,
    name: "bash_outside",
    label: "bash outside the sandbox",
    description: "Run one bash command outside the sandbox: with network and with writing anywhere. Only for a command the task needs and the sandbox stopped. The operator may have to allow it.",
    promptSnippet: "Run a bash command the sandbox stopped",
  };
}

/** Whether Pi will start pi/search.sh for `bin`: its own copy would come first, and the next one on the PATH would follow. */
function searchable(bin) {
  try {
    accessSync(join(search, bin), constants.X_OK);
    return !!own && !existsSync(join(own, "bin", bin));
  } catch {
    return false;
  }
}

function refusal(event, cwd) {
  const { toolName: tool, input } = event;
  // Muya's own tools: Muya itself checks which of them this agent was given.
  if (tool === "bash" || tool === "bash_outside" || tool.startsWith("mcp__muya__")) return;
  if (!READS.has(tool) && !WRITES.has(tool)) return "This tool is not available.";
  if (SEARCHES[tool] && !searchable(SEARCHES[tool])) return "This tool is not available. Search with the shell.";
  if (!inside(input?.path, cwd)) return READS.has(tool) ? "This tool reads only inside the task's folder. The shell can read other files, except private ones." : "Only files in the task's folder can be changed.";
  // Git would run what is written here, later and outside the sandbox.
  if (WRITES.has(tool) && real(resolve(cwd, input?.path ?? "")).toLowerCase().split(sep).includes(".git")) return "Files of git itself cannot be changed.";
}

export default function (agent) {
  if (mode === "auto") {
    if (!profile || !tmp) throw new Error("no sandbox");
    const cwd = process.cwd();
    agent.registerTool(sandboxed(cwd));
    agent.registerTool(outside(cwd));
    process.env.PATH = [search, process.env.PATH].filter(Boolean).join(delimiter);
    const tools = { read: pi.createReadToolDefinition, edit: pi.createEditToolDefinition, write: pi.createWriteToolDefinition, ls: pi.createLsToolDefinition, grep: pi.createGrepToolDefinition };
    for (const [name, create] of Object.entries(tools)) agent.registerTool(contained(create, OPERATIONS[name], cwd));
  }
  // Muya sends no task before it has seen this.
  agent.on("session_start", (_event, ctx) => ctx.ui.setStatus("muya-gate", "ready"));
  agent.on("tool_call", async (event, ctx) => {
    if (mode === "bypass") return;
    if (mode === "auto") {
      const reason = refusal(event, ctx.cwd);
      if (reason) return { block: true, reason };
      if (event.toolName !== "bash_outside") return;
    } else if (READS.has(event.toolName) && inside(event.input?.path, ctx.cwd)) return;
    const question = JSON.stringify({ tool: event.toolName, input: event.input });
    if (await ctx.ui.confirm("muya-ask", question, { signal: ctx.signal })) return;
    return { block: true, reason: "The operator refused this." };
  });
}

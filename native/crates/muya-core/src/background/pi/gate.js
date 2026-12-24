// Muya's permission gate for Pi (docs/prd-background-agents.md, AC9 and rule 6). Pi itself never asks.
// MUYA_PERMISSION: "auto" = file tools stay in the agent's folder and shell commands run in the macOS sandbox MUYA_SANDBOX; one
// that needs more is a question. "bypass" = everything is allowed. Anything else = reading inside the folder is free and every
// other tool call waits for the operator.
// An error in here blocks the call.
import { realpathSync } from "node:fs";
import { basename, dirname, join, resolve, sep } from "node:path";
import { createBashTool } from "@earendil-works/pi-coding-agent";

const READS = new Set(["read", "ls", "grep", "find"]);
const WRITES = new Set(["edit", "write"]);
const { MUYA_PERMISSION: mode, MUYA_SANDBOX: profile, MUYA_SANDBOX_TMP: tmp } = process.env;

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

const quote = (s) => `'${s.replaceAll("'", `'\\''`)}'`;

/** The shell tool, with every command inside the sandbox. */
function sandboxed(cwd) {
  return createBashTool(cwd, {
    exposeSessionEnvironment: false,
    spawnHook: ({ command, cwd, env }) => {
      const { MUYA_SANDBOX, MUYA_SANDBOX_TMP, ...rest } = env;
      return { command: `exec /usr/bin/sandbox-exec -p ${quote(profile)} /bin/bash -c ${quote(command)}`, cwd, env: { ...rest, TMPDIR: tmp } };
    },
  });
}

/** The same without the sandbox. Every use of it is a question. */
function outside(cwd) {
  const tool = createBashTool(cwd, { exposeSessionEnvironment: false });
  return {
    ...tool,
    name: "bash_outside",
    label: "bash outside the sandbox",
    description: "Run one bash command outside the sandbox: with network and with writing anywhere. Only for a command the task needs and the sandbox stopped. The operator may have to allow it.",
    promptSnippet: "Run a bash command the sandbox stopped",
  };
}

function refusal(event, cwd) {
  const { toolName: tool, input } = event;
  // Muya's own tools: Muya itself checks which of them this agent was given.
  if (tool === "bash" || tool === "bash_outside" || tool.startsWith("mcp__muya__")) return;
  if (!READS.has(tool) && !WRITES.has(tool)) return "This tool is not available.";
  if (!inside(input?.path, cwd)) return READS.has(tool) ? "This tool reads only inside the task's folder. The shell can read other files, except private ones." : "Only files in the task's folder can be changed.";
  // Git would run what is written here, later and outside the sandbox.
  if (WRITES.has(tool) && real(resolve(cwd, input?.path ?? "")).toLowerCase().split(sep).includes(".git")) return "Files of git itself cannot be changed.";
}

export default function (pi) {
  if (mode === "auto") {
    if (!profile || !tmp) throw new Error("no sandbox");
    pi.registerTool(sandboxed(process.cwd()));
    pi.registerTool(outside(process.cwd()));
  }
  // Muya sends no task before it has seen this.
  pi.on("session_start", (_event, ctx) => ctx.ui.setStatus("muya-gate", "ready"));
  pi.on("tool_call", async (event, ctx) => {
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

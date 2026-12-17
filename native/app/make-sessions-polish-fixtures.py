#!/usr/bin/env python3 -I
"""Fixtures of the Sessions page polish check (verify-pages.sh), all invented, all under the throwaway HOME in argv[1].

  make-sessions-polish-fixtures.py <home> bin    fake `codex` and `opencode` in ~/.local/bin. They list nothing until
                                                 <home>/.polish-on exists, so the first checks of the script keep their counts.
  make-sessions-polish-fixtures.py <home> data   switch the fakes on, add Claude transcripts with a branch, without any
                                                 folder and 20 days old, and a fake `claude` that logs every `agents` call
                                                 and lists one running session (pol-main-0001).
"""
import json, os, stat, sys, time

home, phase = sys.argv[1], sys.argv[2]
bin_dir = os.path.join(home, ".local", "bin")
projects = os.path.join(home, ".claude", "projects")
report = os.path.join(home, "work", "report")
now = time.time()


def script(name, body):
    os.makedirs(bin_dir, exist_ok=True)
    p = os.path.join(bin_dir, name)
    with open(p, "w") as f:
        f.write("#!/bin/sh\n" + body + "\n")
    os.chmod(p, os.stat(p).st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


def iso(t):
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(t))


def transcript(sid, title, age, cwd, branch, text):
    t = now - age
    base = {"timestamp": iso(t)}
    if cwd:
        base["cwd"] = cwd
    if branch:
        base["gitBranch"] = branch
    lines = [
        dict(base, type="user", message={"role": "user", "content": text}),
        dict(base, type="assistant", message={"role": "assistant", "content": [{"type": "text", "text": "ok: " + text}]}),
        {"type": "custom-title", "customTitle": title, "sessionId": sid},
    ]
    d = os.path.join(projects, (cwd or "/nowhere/" + sid).replace("/", "-"))
    os.makedirs(d, exist_ok=True)
    p = os.path.join(d, sid + ".jsonl")
    with open(p, "w") as f:
        for l in lines:
            f.write(json.dumps(l, separators=(",", ":")) + "\n")
    os.utime(p, (t, t))


if phase == "bin":
    marker = os.path.join(home, ".polish-on")
    script("codex", f"""if [ "$2" = "--help" ]; then exit 0; fi
while read -r line; do
  case "$line" in
    *'"id":2'*)
      if [ -f '{marker}' ]; then
        echo '{{"id":2,"result":{{"data":[{{"id":"0199aaaa-bbbb-cccc-dddd-eeeeffff0000","name":"fix the parser (codex)","cwd":"{report}","createdAt":'$(( $(date +%s) - 3600 ))',"gitInfo":{{"branch":"dev"}},"status":{{"type":"idle"}}}}]}}}}'
      else
        echo '{{"id":2,"result":{{"data":[]}}}}'
      fi
      exit 0;;
  esac
done""")
    script("opencode", f"""case "$*" in
  *"session list"*)
    if [ -f '{marker}' ]; then
      echo '[{{"id":"ses_polish1","title":"refactor auth (opencode)","updated":'$(( $(date +%s) - 1800 ))'000,"created":'$(( $(date +%s) - 7200 ))'000,"directory":"{report}"}}]'
    else
      echo '[]'
    fi;;
  *) echo "Usage: opencode";;
esac""")
elif phase == "data":
    transcript("pol-main-0001", "Polish branch main", 7200, report, "main", "tune the polish on the main branch")
    transcript("pol-feat-0002", "Polish branch feature", 9000, report, "feat/x", "work on the polish feature branch")
    transcript("pol-nocwd-0003", "Polish no folder", 10800, "", None, "a transcript that never recorded a folder")
    transcript("pol-old-0004", "Polish old session", 20 * 86400, report, "main", "an old polish conversation")
    log = os.path.join(home, "claude-calls.log")
    live = json.dumps([{"sessionId": "pol-main-0001", "name": "Live polish", "cwd": report, "kind": "interactive", "state": "idle"}])
    script("claude", f"""if [ "$1" = agents ]; then echo "agents $(date +%s) $PPID" >> '{log}'; echo '{live}'; exit 0; fi
sleep 2
echo '{{"result":"fake run ok","is_error":false,"total_cost_usd":0.02}}'""")
    open(os.path.join(home, ".polish-on"), "w").close()
print("ok", phase)

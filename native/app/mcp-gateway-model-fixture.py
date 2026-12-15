#!/usr/bin/python3
"""A model CLI fixture for verify-mcp-gateway.sh. Runs only in the throwaway HOME."""
import json
import os
from pathlib import Path
import sys
import time

home = Path(os.environ["HOME"])
if "--help" in sys.argv:
    print("-p --model --output-format --no-session-persistence --effort --tools --setting-sources "
          "--strict-mcp-config --mcp-config --settings --system-prompt --disable-slash-commands")
elif "--version" in sys.argv:
    print("2.1.346")
elif sys.argv[1:3] == ["agents", "--json"]:
    # The session registry is not a model call: when the verifier runs inside a Claude session, answer with the real
    # CLI's registry so the broker can bind that session (step 8); model calls (-p) stay on this fixture.
    real = os.environ.get("MUYA_FIXTURE_REAL_CLAUDE", "")
    if real and os.access(real, os.X_OK):
        os.execv(real, [real, "agents", "--json"])
    print("[]")
elif "-p" in sys.argv:
    prompt = sys.stdin.read()
    call = {"args": sys.argv[1:], "prompt": prompt, "pid": os.getpid(), "cwd": os.getcwd()}
    with (home / "model-calls.jsonl").open("a") as log:
        log.write(json.dumps(call) + "\n")
    payload = json.loads(prompt.splitlines()[-1])
    if payload["query"].startswith("parallel"):
        time.sleep(0.5)
    if "fixture failure exit" in payload["query"]:
        sys.exit(1)
    if "fixture failure hang" in payload["query"]:
        time.sleep(30)
    if "fixture failure outside" in payload["query"]:
        print(json.dumps({"result": json.dumps(["external.injected"])}))
    elif "fixture failure" in payload["query"]:
        print("invalid model output")
    else:
        ids = [candidate["id"] for candidate in payload["candidates"]]
        if len(ids) >= 2:
            print(json.dumps({"result": json.dumps([ids[1], "external.injected", ids[1], ids[0]])}))
        elif ids:
            print(json.dumps({"result": json.dumps(ids)}))
        else:
            print(json.dumps({"result": "[]"}))
else:
    sys.exit(1)

#!/usr/bin/env python3
"""Local companion fixture. WDIO copies this script into a per-run directory."""
import json
from pathlib import Path
import sys
import uuid

ROOT = Path(__file__).resolve().parent
if not (ROOT / ".fixture").is_file() or sys.argv[1:] != ["--raw-composer-stdio"]:
    sys.exit("Run this fixture only in an isolated test directory")
TAB = "plugin://browser@openai-bundled?mention=tab-v1&browserId=fixture&tabId=7&title=Fixture%20tab&url=https%3A%2F%2Ffixture.invalid%2Fpage"
OBJECTS = {
    TAB: ("Fixture tab", "FIXTURE_TAB_CONTENT_73"),
    "chatgpt-conversation://fixture-history": ("Fixture research history", "FIXTURE_CHAT_OBJECT_51"),
    "space://fixture-space/page-7": ("Fixture Space page", "FIXTURE_SPACE_OBJECT_62"),
}
envelope = json.load(sys.stdin)
request = envelope["request"]
scope = envelope["scope"]
op = request["action"]
if op == "send" and (ROOT / "disconnect").exists():
    sys.exit(42)

def execute():
    if envelope["version"] != 1:
        raise ValueError("Unsupported request version")
    if op == "catalog":
        return {"commands": ["cloud-environment", "cloud", "local", "chat", "pet"],
                "environments": [{"id": "fixture-cloud", "name": "Fixture cloud environment"}],
                "projects": [{"id": "fixture-project", "name": "Fixture local project"}],
                "items": [{"kind": "host", "name": name, "path": uri} for uri, (name, _) in OBJECTS.items()]}
    if op == "resolve":
        ref = request["reference"]
        if ref["path"] == TAB and (ROOT / "tab-closed").exists():
            raise ValueError("The selected tab snapshot is stale")
        name, text = OBJECTS[ref["path"]]
        if name != ref["name"]:
            raise ValueError("Stale fixture object")
        return {"path": ref["path"], "text": text}
    if op == "pet":
        marker = ROOT / "pet-awake"
        if marker.exists():
            marker.unlink()
            return {"awake": False}
        marker.touch()
        return {"awake": True}
    if op == "open":
        mode = request["mode"]
        if {"cloud": "fixture-cloud", "local": "fixture-project", "chat": None}[mode] != request.get("target"):
            raise ValueError("Wrong target")
        handle = str(uuid.uuid4())
        (ROOT / handle).write_text(json.dumps({"scope": scope, "mode": mode}))
        return {"chat": handle, "text": f"Opened {mode} fixture"}
    handle = str(uuid.UUID(request["chat"]))
    record = ROOT / handle
    chat = json.loads(record.read_text())
    if chat["scope"] != scope:
        raise ValueError("Wrong fixture scope")
    if op == "send":
        return {"text": f'{chat["mode"]} fixture received: {request["text"]}'}
    if op == "close":
        record.unlink()
        return {}
    raise ValueError("Unsupported fixture action")

try:
    print(json.dumps({"version": 1, "result": execute()}))
except (ValueError, KeyError, OSError) as exc:
    print(json.dumps({"version": 1, "error": str(exc)}))

"""Minimal ACP agent for tests of tool-call rows. Reports tool calls the way
claude-agent-acp does: the first `tool_call` carries the title, kind and input, later
`tool_call_update`s only what changed.

Prompts:
- "start": a shell call that keeps running past the end of the turn, plus calls that
  come without a title (only their input says what they do).
- "finish": the running call completes (status and output only).
- "rename": a call renamed right after it starts, then a long quiet spell.
"""

import json
import sys
import time


def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()


def update(sid, upd):
    send({"jsonrpc": "2.0", "method": "session/update",
          "params": {"sessionId": sid, "update": upd}})


def meta(name):
    return {"claudeCode": {"toolName": name}}


while True:
    line = sys.stdin.readline()
    if not line:
        sys.exit(0)
    msg = json.loads(line)
    method, mid = msg.get("method"), msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {
            "protocolVersion": 1, "agentCapabilities": {}, "authMethods": []}})
    elif method in ("session/new", "session/resume", "session/load"):
        send({"jsonrpc": "2.0", "id": mid,
              "result": {"sessionId": msg["params"].get("sessionId", "rows-session")}})
    elif method == "session/prompt":
        sid = msg["params"]["sessionId"]
        text = "".join(b.get("text", "") for b in msg["params"]["prompt"])
        if "finish" in text:
            update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": "long",
                         "status": "completed",
                         "content": [{"type": "content", "content": {"type": "text", "text": "slept"}}]})
        elif "rename" in text:
            update(sid, {"sessionUpdate": "tool_call", "toolCallId": "ren", "_meta": meta("Bash"),
                         "status": "pending", "title": "Terminal", "kind": "execute", "rawInput": {}})
            update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": "ren",
                         "title": "make test", "rawInput": {"command": "make test"}})
            time.sleep(1.5)
            update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": "ren", "status": "completed"})
        else:
            update(sid, {"sessionUpdate": "tool_call", "toolCallId": "long", "_meta": meta("Bash"),
                         "status": "pending", "title": "sleep 600", "kind": "execute",
                         "rawInput": {"command": "sleep 600", "description": "Wait"}})
            update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": "long",
                         "status": "in_progress"})
            update(sid, {"sessionUpdate": "tool_call", "toolCallId": "bare", "status": "in_progress",
                         "rawInput": {"command": "ls -la"}})
            update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": "bare", "status": "completed"})
            update(sid, {"sessionUpdate": "tool_call", "toolCallId": "read", "_meta": meta("Read"),
                         "status": "pending", "title": "", "rawInput": {"file_path": "/src/main.rs"}})
            update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": "read", "status": "completed"})
        send({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}})
    elif mid is not None and method is not None:
        send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "unsupported"}})

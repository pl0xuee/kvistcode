"""Codex app-server stand-in that reports, in each turn's reply, the approval policy and
sandbox its thread started with and what that turn asked for."""
import json, sys

def send(m):
    sys.stdout.write(json.dumps(m) + "\n"); sys.stdout.flush()

start = ""
n = 0
while True:
    line = sys.stdin.readline()
    if not line:
        sys.exit(0)
    msg = json.loads(line); method = msg.get("method"); mid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
    elif method == "thread/start":
        p = msg["params"]
        start = "%s/%s" % (p.get("approvalPolicy"), p.get("sandbox"))
        send({"jsonrpc": "2.0", "id": mid, "result": {"thread": {"id": "th1"}, "model": "m",
              "approvalPolicy": p.get("approvalPolicy")}})
    elif method == "model/list":
        send({"jsonrpc": "2.0", "id": mid, "result": {"data": []}})
    elif method == "turn/start":
        n += 1
        p = msg["params"]
        tid = "t%d" % n
        sandbox = (p.get("sandboxPolicy") or {}).get("type", "unchanged")
        send({"jsonrpc": "2.0", "id": mid, "result": {"turn": {"id": tid}}})
        send({"jsonrpc": "2.0", "method": "turn/started", "params": {"threadId": "th1", "turn": {"id": tid}}})
        text = "start=%s turn=%s/%s" % (start, p.get("approvalPolicy"), sandbox)
        send({"jsonrpc": "2.0", "method": "item/completed", "params": {"threadId": "th1",
              "item": {"id": "m%d" % n, "type": "agentMessage", "text": text}}})
        send({"jsonrpc": "2.0", "method": "turn/completed", "params": {"threadId": "th1",
              "turn": {"id": tid, "status": "completed"}}})
    elif mid is not None and method is not None:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})

"""Codex app-server stand-in whose model/list names each model's reasoning efforts.
A turn's message reports the model and effort it was sent with. `thread/compact/start`
answers without a turn id and starts the compaction turn a moment later; it runs until
interrupted (or ends on its own after 3 seconds, saying so)."""
import json, queue, sys, threading, time

def send(m):
    sys.stdout.write(json.dumps(m) + "\n"); sys.stdout.flush()

def note(method, params):
    send({"jsonrpc": "2.0", "method": method, "params": params})

lines = queue.Queue()
def reader():
    for line in sys.stdin:
        lines.put(line)
    lines.put(None)
threading.Thread(target=reader, daemon=True).start()

def read(timeout=None):
    line = lines.get(timeout=timeout)
    if line is None:
        sys.exit(0)
    return json.loads(line)

MODELS = [
    {"id": "m1", "model": "m1", "displayName": "M1", "description": "",
     "supportedReasoningEfforts": [{"reasoningEffort": "low", "description": "Fast"},
                                   {"reasoningEffort": "high", "description": "Deep"}],
     "defaultReasoningEffort": "high"},
    {"id": "m2", "model": "m2", "displayName": "M2", "description": "",
     "supportedReasoningEfforts": [{"reasoningEffort": "minimal", "description": ""},
                                   {"reasoningEffort": "low", "description": ""}],
     "defaultReasoningEffort": "low"},
]

n = 0
while True:
    msg = read(); method = msg.get("method"); mid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
    elif method == "thread/start":
        send({"jsonrpc": "2.0", "id": mid, "result": {"thread": {"id": "th1"}, "model": "m1"}})
    elif method == "model/list":
        send({"jsonrpc": "2.0", "id": mid, "result": {"data": MODELS}})
    elif method == "turn/start":
        n += 1; tid = "t%d" % n; p = msg["params"]
        send({"jsonrpc": "2.0", "id": mid, "result": {"turn": {"id": tid}}})
        note("turn/started", {"threadId": "th1", "turn": {"id": tid}})
        text = "model=%s effort=%s" % (p.get("model"), p.get("effort", "none"))
        note("item/completed", {"threadId": "th1", "item": {"id": "m%d" % n, "type": "agentMessage", "text": text}})
        note("turn/completed", {"threadId": "th1", "turn": {"id": tid, "status": "completed"}})
    elif method == "thread/compact/start":
        # A cancel usually arrives before this answer, sometimes between it and turn/started.
        time.sleep(0.6)
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
        time.sleep(0.6)
        note("turn/started", {"threadId": "th1", "turn": {"id": "tc"}})
        deadline = time.time() + 3
        stopped = False
        while time.time() < deadline:
            try:
                r = read(timeout=max(0.01, deadline - time.time()))
            except queue.Empty:
                break
            if r.get("method") == "turn/interrupt" and r["params"].get("turnId") == "tc":
                send({"jsonrpc": "2.0", "id": r["id"], "result": {}})
                stopped = True
                break
            if r.get("id") is not None and r.get("method"):
                send({"jsonrpc": "2.0", "id": r["id"], "result": {}})
        if stopped:
            note("turn/completed", {"threadId": "th1", "turn": {"id": "tc", "status": "interrupted"}})
        else:
            note("item/completed", {"threadId": "th1", "item": {"id": "mc", "type": "agentMessage", "text": "compact ran to the end"}})
            note("turn/completed", {"threadId": "th1", "turn": {"id": "tc", "status": "completed"}})
    elif mid is not None and method is not None:
        send({"jsonrpc": "2.0", "id": mid, "result": {}})

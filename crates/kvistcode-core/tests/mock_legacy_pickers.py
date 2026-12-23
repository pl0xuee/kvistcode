"""Mock ACP agent whose Mode and Model pickers come only from session/new's legacy
`modes`/`models`; its `configOptions` (and every later update of them) hold just "effort".
With the argument "stuck" it answers a change of the effort but keeps the old one."""

import json
import sys

STUCK = "stuck" in sys.argv[1:]
effort = "low"


def send(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()


def options():
    return [{
        "id": "effort",
        "name": "Effort",
        "type": "select",
        "currentValue": effort,
        "options": [{"value": "low", "name": "Low"}, {"value": "high", "name": "High"}],
    }]


while True:
    line = sys.stdin.readline()
    if not line:
        sys.exit(0)
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {
            "protocolVersion": 1, "agentCapabilities": {}, "authMethods": []}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": mid, "result": {
            "sessionId": "s1",
            "configOptions": options(),
            "modes": {"currentModeId": "default", "availableModes": [
                {"id": "default", "name": "Default"}, {"id": "plan", "name": "Plan"}]},
            "models": {"currentModelId": "small", "availableModels": [
                {"modelId": "small", "name": "Small"}, {"modelId": "big", "name": "Big"}]},
        }})
    elif method == "session/set_config_option":
        if not STUCK:
            effort = msg["params"]["value"]
        send({"jsonrpc": "2.0", "id": mid, "result": {"configOptions": options()}})
    elif method in ("session/set_mode", "session/set_model"):
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
    elif method == "session/prompt":
        sid = msg["params"]["sessionId"]
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {
            "sessionUpdate": "config_option_update", "configOptions": options()}}})
        send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "done"}}}})
        send({"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}})
    elif mid is not None and method is not None:
        send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "unsupported"}})

#!/usr/bin/env bash
# Starts a headless Turu without a login and asks it something through turu-mcp, the way an MCP
# client would (docs/MCP.md): the two programs run and speak to each other. Turu loads the game's
# login screen as it always does (from the network) but logs in to nothing and touches no account.
#
#   docker/mcp-smoke-test.sh local <turu> <turu-mcp>   # programs built here, a scratch data folder
#   docker/mcp-smoke-test.sh docker <image>            # the image, in a throwaway container
#
# Passes (exit 0) when turu-mcp lists its tools (`status` among them, no gated one: nothing is
# allowed) and answers `status` with a summary from Turu, not a tool error.
set -Eeuo pipefail

mode="${1:-}"
token="smoke-agent-token-smoke-agent-token-0"
full="smoke-full-token-smoke-full-token-00"
work="$(mktemp -d)"
pid=""
container=""
cleanup() {
    if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; fi
    if [[ -n "$container" ]]; then docker rm -f "$container" >/dev/null 2>&1 || true; fi
    rm -rf "$work"
}
trap cleanup EXIT

# Turu's own log, to see why it failed.
show_log() {
    if [[ -n "$container" ]]; then docker logs "$container" 2>&1 | tail -30 >&2 || true; fi
    if [[ -f "$work/turu.log" ]]; then tail -30 "$work/turu.log" >&2; fi
}
fail() {
    echo "mcp-smoke-test: $*" >&2
    show_log
    exit 1
}

# The client's side: the handshake, the tool list and `status` sent to turu-mcp's stdin (its
# command is the arguments), its answers read as JSON-RPC until `status`'s arrives, then checked.
cat >"$work/client.py" <<'PY'
import json, subprocess, sys, threading

proc = subprocess.Popen(sys.argv[1:], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
def send(message):
    proc.stdin.write(json.dumps(message) + "\n")
    proc.stdin.flush()
answers = {}
def read():
    for line in proc.stdout:
        message = json.loads(line)
        if "id" in message and "method" not in message:
            answers[message["id"]] = message
            # Handled at once, so answered in any order.
            if 2 in answers and 3 in answers:
                return
reader = threading.Thread(target=read, daemon=True)
reader.start()
send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
    "protocolVersion": "2025-06-18", "capabilities": {},
    "clientInfo": {"name": "smoke", "version": "0"}}})
send({"jsonrpc": "2.0", "method": "notifications/initialized"})
send({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
send({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
      "params": {"name": "status", "arguments": {}}})
reader.join(60)
proc.kill()

def fail(why):
    sys.exit(f"{why}: {json.dumps(answers)[:2000]}")
tools = answers.get(2, {}).get("result", {}).get("tools")
if not tools:
    fail("no tool list")
names = {tool["name"] for tool in tools}
if "status" not in names:
    fail("no status tool")
gated = names & {"sell", "discard", "relogin", "send_packet", "flash_call", "snippet",
                 "run_goal", "army", "chat", "send_chat"}
if gated:
    fail(f"gated tools listed with nothing allowed: {sorted(gated)}")
result = answers.get(3, {}).get("result")
if not result:
    fail("no answer to status")
if result.get("isError"):
    fail("status was a tool error")
text = json.loads(result["content"][0]["text"])
if not text.get("summary"):
    fail("status had no summary")
print(text["summary"])
PY

case "$mode" in
local)
    # Absolute: Turu runs in a folder of its own.
    turu="$(cd "$(dirname "${2:?the turu program}")" && pwd -P)/$(basename "$2")"
    mcp="$(cd "$(dirname "${3:?the turu-mcp program}")" && pwd -P)/$(basename "$3")"
    port="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')"
    mkdir -p "$work/data" "$work/run"
    # A data folder of its own, so nothing of yours is read or written.
    (cd "$work/run" && exec env TURU_DATA_DIR="$work/data" TURU_API_TOKEN="$full" \
        TURU_AGENT_TOKEN="$token" "$turu" --headless "--api=127.0.0.1:$port" >"$work/turu.log" 2>&1) &
    pid=$!
    ask=(env TURU_AGENT_TOKEN="$token" TURU_API_URL="http://127.0.0.1:$port" "$mcp")
    alive() { kill -0 "$pid" 2>/dev/null; }
    up() { grep -q "Control API on http://" "$work/turu.log" 2>/dev/null; }
    ;;
docker)
    image="${2:?the image}"
    container="turu-mcp-smoke-$$"
    docker run -d --name "$container" -e TURU_API_TOKEN="$full" -e TURU_AGENT_TOKEN="$token" \
        "$image" >/dev/null
    ask=(docker exec -i -e TURU_AGENT_TOKEN="$token" "$container" turu-mcp)
    alive() { [[ "$(docker inspect -f '{{.State.Running}}' "$container" 2>/dev/null)" == true ]]; }
    # The image has no curl: Turu says when its API listens. Read whole, not through a pipe
    # `grep -q` would close early.
    up() {
        local logs
        logs="$(docker logs "$container" 2>&1)" || return 1
        grep -q "Control API on http://" <<<"$logs"
    }
    ;;
*)
    echo "usage: $0 local <turu> <turu-mcp> | docker <image>" >&2
    exit 2
    ;;
esac

# Turu's control API, up within two minutes, or why not.
ready=false
for _ in $(seq 1 120); do
    if up; then
        ready=true
        break
    fi
    alive || fail "Turu stopped before its control API was up"
    sleep 1
done
[[ "$ready" == true ]] || fail "Turu's control API wasn't up within 120 s"

summary="$(python3 "$work/client.py" "${ask[@]}")" || fail "turu-mcp's answers"
echo "turu-mcp answered status through Turu's control API: $summary"

"""Speaks to `touchdown mcp` as a coding agent does, with one call, and then it is gone.   agent.py ERA PERSON TOOL [ARGUMENTS]
ERA is `newest` or `handshake`. PERSON is what whoever sits there does when asked: yes, no, other (types another name), late (says yes once there is a file $GO, and no when asked again), or nobody. Prints what they were asked, after `?`, and the answer. Ends with 0, or with 3 if the tool says that it did not work."""
import json, os, subprocess, sys, time
ERA, PERSON, TOOL = sys.argv[1:4]
given = json.loads(sys.argv[4]) if len(sys.argv) > 4 else {}
run = subprocess.Popen(["touchdown", "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
number = asked = 0
def send(message): run.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n"); run.stdin.flush()
def heard(): return json.loads(run.stdout.readline())
def person(form):
    print("? " + form["message"].replace("\n", "\n? "), flush=True)
    global asked; asked += 1
    while PERSON == "late" and asked == 1 and not os.path.exists(os.environ["GO"]): time.sleep(.2)
    if PERSON == "no" or asked > 1: return {"action": "decline"}
    return {"action": "accept", "content": {"name": "another" if PERSON == "other" else given["name"]}}
def ask(method, params):
    global number
    able = {} if PERSON == "nobody" else {"elicitation": {"form": {}}}
    if ERA == "newest": params["_meta"] = {"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": able}
    elif method == "initialize": params["capabilities"] = able
    number += 1; send({"id": number, "method": method, "params": params}); began = time.monotonic()
    while True:
        message = heard()
        if "method" in message:  # a question of an earlier era, or a word on how far it is
            if "id" in message: send({"id": message["id"], "result": person(message["params"])})
            continue
        assert message["id"] == number and "error" not in message, message
        # Some clients wait for a minute, and no longer.
        assert time.monotonic() - began < 55, "no answer for too long"
        result = message["result"]
        if ERA == "newest": assert result["resultType"] in ("complete", "input_required"), result
        if result.get("resultType") != "input_required": return result
        answers = {key: person(one["params"]) for key, one in result["inputRequests"].items()}
        params = {**params, "inputResponses": answers, "requestState": result["requestState"]}
        number += 1; send({"id": number, "method": method, "params": params}); began = time.monotonic()
if ERA == "handshake":
    assert ask("initialize", {"protocolVersion": "2025-11-25", "clientInfo": {"name": "test", "version": "1"}})["protocolVersion"] == "2025-11-25"
    send({"method": "notifications/initialized"})
else: assert ask("server/discover", {})["supportedVersions"] == ["2026-07-28"]
assert TOOL in [tool["name"] for tool in ask("tools/list", {})["tools"]]
result = ask("tools/call", {"name": TOOL, "arguments": given})
print(result["content"][0]["text"], flush=True)
run.kill()  # the agent is gone at once, and what it began goes on
sys.exit(3 if result["isError"] else 0)

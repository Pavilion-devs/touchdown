"""Presses the buttons itself when Cloudflare gave no link, so that the run still shows what it is for.
alone.py PORT   Orders, kills a landing halfway, lands, and says what came of it, for the page of the run on GitHub."""
import json
import sys
import time
import urllib.request

AT, ME, LONGEST = f"http://127.0.0.1:{sys.argv[1]}", "thisrunitself", 1500
OVER = ("checked", "failed", "closed")


def ask(path, press=False):
    for _ in range(10):
        try:
            with urllib.request.urlopen(urllib.request.Request(AT + path, method="POST" if press else "GET"), timeout=40) as answer:
                return json.load(answer)
        except (OSError, ValueError):
            time.sleep(1)
    sys.exit("the page does not answer")


def until(*phases):
    while time.time() < end:
        state = ask(f"/state?me={ME}")
        if state["phase"] in phases or state["phase"] in OVER:
            return state
        time.sleep(0.5)
    sys.exit(f"it took longer than {LONGEST} s")


end = time.time() + LONGEST
print("## It landed without you\n\nCloudflare gave no link this time, so nobody could press the buttons. The run did it itself:\n")
state = until("ready")
if state["phase"] == "ready":
    ask(f"/order?me={ME}", press=True)
    ask("/kill", press=True)
    state = until("settled", "landed")
    if state["phase"] == "settled":
        settled = state["stages"][-1][2]
        # The page counts the customers' longest wait from what they wrote down, which takes a moment.
        time.sleep(1)
        gap = ask(f"/state?me={ME}")["gap"]
        print(f"1. **It began to land the server, and killed Touchdown halfway.** The old server went on by itself. Its customers went {gap:.1f} s without an order, and all {settled['orders']:,} orders that it had confirmed are there.")
        if until("ready")["phase"] == "ready":
            ask(f"/order?me={ME}", press=True)
            ask("/land", press=True)
    state = until("checked")
if state["phase"] != "checked":
    print("Then something went wrong. The log of this run says what. Please start it again.")
    sys.exit(1)
time.sleep(1)
state = ask(f"/state?me={ME}")
checked, mine = state["stages"][-1][2], state["mine"]
print(f"1. **It landed the server.** The new one runs on Virtax. The customers went {state['gap']:.1f} s without an order. "
      + (f"All {checked['orders']:,} orders that the old server had confirmed are on the new one" + (f", and so are the {len(mine)} that this run placed itself." if mine and all(order.get("there", True) for order in mine) else ".")
         if checked["well"] else "**Orders are missing on the new one.** The log of this run says which."))
print("\nTo press the buttons yourself, run it again. Or see a recording: [usetouchdown.xyz/replay](https://usetouchdown.xyz/replay/).")
sys.exit(0 if checked["well"] else 1)

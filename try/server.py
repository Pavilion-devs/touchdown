"""The page on which a server lands. It tells what try.sh and the customers write down, takes orders from whoever looks, and
writes down which button they pressed.   server.py OUT_DIR PORT"""
import collections
import http.server
import json
import pathlib
import re
import subprocess
import sys
import threading
import time
import uuid

OUT, HERE = pathlib.Path(sys.argv[1]), pathlib.Path(__file__).parent
SITE, OLD = HERE.parent / "site", "http://198.51.100.10/"
FILES = {"/": (HERE / "page.html", "text/html; charset=utf-8"), "/live.js": (HERE / "live.js", "text/javascript; charset=utf-8")}
FILES |= {f"/{name}": (SITE / name, kind) for name, kind in (("style.css", "text/css"), ("scene.js", "text/javascript; charset=utf-8"))}
FILES |= {f"/fonts/{font.name}": (font, "font/woff2") for font in (SITE / "fonts").glob("*.woff2")}
BUTTONS = {"land", "kill"}
SHOWN, STEP = 60, 0.5  # seconds in the chart, and that one bar stands for


class Follow:
    """The lines that were added to a file since the last look."""

    def __init__(self, name):
        self.path, self.at, self.rest = OUT / name, 0, ""

    def new(self):
        try:
            with open(self.path) as file:
                if file.seek(0, 2) < self.at:
                    self.at, self.rest = 0, ""  # another file by that name
                file.seek(self.at)
                text = self.rest + file.read()
                self.at = file.tell()
        except OSError:
            return []
        *lines, self.rest = text.split("\n")
        return lines


class Shop:
    """All that is known, and those who order from the page."""

    def __init__(self):
        # The orders are those of the last minutes, as there are hundreds each second.
        self.lock, self.stages, self.orders, self.count = threading.Lock(), [], collections.deque(), collections.Counter()
        self.start, self.pressed, self.gaps = None, 0, {}
        self.visitor, self.waiting, self.mine, self.copied = None, {}, {}, 0
        self.there, self.recent = None, collections.deque()
        self.files = Follow("stages.txt"), Follow("clients.txt"), Follow("events.txt")
        threading.Thread(target=self.follow, daemon=True).start()

    def follow(self):
        while True:
            stages, orders, events = (file.new() for file in self.files)
            with self.lock:
                for line in stages:
                    when, name, more = (line.split(" ", 2) + [""])[:3]
                    self.stages.append((float(when), name, json.loads(more or "{}")))
                    if name == "open":
                        self.start = self.stages[-1][2]["start"]
                    if name == "copying":
                        self.copied = 0
                    if name == "checked":
                        self.there = {int(number) for number in (OUT / "there.txt").read_text().split()}
                for done, of in re.findall(r'"done":(\d+),"event":"progress","of":(\d+)', "\n".join(events)):
                    self.copied = int(done) / int(of)
                # Those that begin with # tell of trouble.
                for when, who, number in (line.split() for line in orders if re.fullmatch(r"[\d.]+ (old|new) \d+", line)):
                    self.orders.append((float(when), who))
                    self.count[who] += 1
                while self.orders and self.orders[0][0] < time.time() - 200:
                    self.orders.popleft()
            time.sleep(0.1)

    def phase(self):
        return self.stages[-1][1] if self.stages else "tools"

    def order(self, me):
        """Orders for somebody who looks, and waits for the answer."""
        with self.lock:
            now = time.time()
            while self.recent and self.recent[0] < now - 1:
                self.recent.popleft()
            if len(self.recent) >= 20:
                return {"error": "too many orders at once"}
            if not self.start or self.phase() in ("failed", "closed"):
                return {"error": "the shop is not open"}
            self.recent.append(now)
            if self.visitor is None or self.visitor.poll() is not None:
                self.visitor = subprocess.Popen(["sudo", "ip", "netns", "exec", "street", sys.executable, "-u", str(HERE / "visitor.py"), OLD], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
                threading.Thread(target=self.answers, args=(self.visitor,), daemon=True).start()
            word, done = uuid.uuid4().hex, threading.Event()
            self.waiting[word] = [done, None]
            self.visitor.stdin.write(word + "\n")
            self.visitor.stdin.flush()
        done.wait(30)
        with self.lock:
            answer = self.waiting.pop(word)[1]
            if answer is None:
                return {"error": "nobody answered"}
            # Who has not ordered for the longest is forgotten first.
            self.mine[me] = [*self.mine.pop(me, [])[-99:], answer]
            while len(self.mine) > 500:
                del self.mine[next(iter(self.mine))]
            return answer

    def answers(self, visitor):
        for line in visitor.stdout:
            word, number, start, seconds, tries, when = line.split()
            with self.lock:
                who = "old" if start == self.start else "new"
                if int(number):
                    self.count[who] += 1
                    with open(OUT / "visitors.txt", "a") as file:
                        file.write(f"{when} {who} {number}\n")
                if word in self.waiting and int(number):
                    self.waiting[word][1] = {"number": int(number), "by": who, "start": start[:8], "seconds": float(seconds), "tries": int(tries)}
                if word in self.waiting:
                    self.waiting[word][0].set()

    def press(self, button):
        with self.lock:
            # One press for each time that there is something to press, whoever is first.
            if self.phase() != "ready" or self.pressed == len(self.stages):
                return {"error": "not now"}
            self.pressed = len(self.stages)
            with open(OUT / "pressed.txt", "a") as file:
                file.write(button + "\n")
            return {"pressed": button}

    def gap(self):
        """How long the customers went without an order at the last landing, once they have one again."""
        held = next((when for when, name, _ in reversed(self.stages) if name == "held"), None)
        if held is None or held in self.gaps:
            return self.gaps.get(held)
        around = sorted((when, who) for when, who in self.orders if held - 2 < when < held + 90)
        first = next((when for when, who in around if who == "new"), None)
        if first:
            gap = first - max((when for when, who in around if who == "old"), default=first)
        else:
            # The old one went on by itself. What comes after that does not count any more.
            end = next((when for when, name, _ in self.stages if name == "went_on" and when > held), held + 90)
            gap = max((after - before for (before, _), (after, _) in zip(around, around[1:]) if held < after < end), default=None)
        if gap is not None and self.phase() in ("checked", "settled"):
            self.gaps[held] = gap
        return gap

    def state(self, me):
        with self.lock:
            now = time.time()
            first = int(now / STEP) - int(SHOWN / STEP) + 1
            bars = [[0, 0] for _ in range(int(SHOWN / STEP))]
            for when, who in reversed(self.orders):
                at = int(when / STEP) - first
                if at < 0:
                    break
                if at < len(bars):
                    bars[at][who == "new"] += 1
            state = {"phase": self.phase(), "waits": self.pressed == len(self.stages) and self.pressed > 0, "now": now, "old": self.count["old"], "new": self.count["new"], "bars": bars,
                     "stages": [[when, name, more] for when, name, more in self.stages], "gap": self.gap(), "copied": self.copied}
            state["mine"] = [{**order, **({"there": order["number"] in self.there} if self.there is not None and order["by"] == "old" else {})} for order in self.mine.get(me, [])]
            return state


SHOP = Shop()


class Page(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    timeout = 60

    def answer(self, status, kind, body, keep="no-store"):
        self.send_response(status)
        for name, value in (("Content-Type", kind), ("Content-Length", str(len(body))), ("Cache-Control", keep), ("X-Content-Type-Options", "nosniff"), ("Referrer-Policy", "no-referrer"),
                            ("Content-Security-Policy", "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'")):
            self.send_header(name, value)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def say(self, what, status=200):
        self.answer(status, "application/json", json.dumps(what, separators=(",", ":")).encode())

    def me(self):
        """Who looks: a word that their page made up."""
        found = re.fullmatch(r"/\w+\?me=([a-z0-9]{8,40})", self.path)
        return found[1] if found else None

    def do_GET(self):
        if self.path in FILES:
            file, kind = FILES[self.path]
            return self.answer(200, kind, file.read_bytes(), "max-age=3600" if "font" in kind else "no-store")
        if self.path.startswith("/state?") and self.me():
            return self.say(SHOP.state(self.me()))
        self.say({"error": "not here"}, 404)

    do_HEAD = do_GET

    def do_POST(self):
        # Nothing that is sent along is needed, and what is not read would be taken for the next request.
        self.close_connection = True
        if self.path.startswith("/order?") and self.me():
            return self.say(SHOP.order(self.me()))
        if self.path[1:] in BUTTONS:
            return self.say(SHOP.press(self.path[1:]))
        self.say({"error": "not here"}, 404)

    def log_message(self, *_):
        pass


class Server(http.server.ThreadingHTTPServer):
    request_queue_size = 128


Server(("127.0.0.1", int(sys.argv[2])), Page).serve_forever()

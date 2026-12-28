"""Makes `replays.json` for the site from a run of touchdown/test/words.sh.   replays.py RESULTS_FOLDER

The orders are those that the clients of the test were told are confirmed, from its clients.txt, in quarters of a second. Second 6 of
each replay is when the old server confirmed its last order before the pause. What is said, and when, is from began.txt, broken.txt and words.txt."""
import json
import pathlib
import re
import sys

BEFORE, LONG, EACH = 6, 16, 0.25
folder = pathlib.Path(sys.argv[1])
began = {name: float(at) for name, at in (line.split() for line in (folder / "began.txt").read_text().splitlines())}
# The clients are ended in the middle of a line, and what went wrong begins with `#`.
orders = sorted((float(at), who) for at, who in re.findall(r"^([\d.]+) (old|new) \d+$", (folder / "clients.txt").read_text(), re.M))


def said(name):
    lines = (line.split(" ", 2) for line in (folder / f"{name}.txt").read_text().splitlines())
    return [(began[name] + float(line[0]), line[1], line[2] if len(line) > 2 else "") for line in lines]


def replay(name, held, more):
    """The pause in which `held` was, with lines of `more(seconds without service, since)`. A longer one may come later, from something else."""
    near = [at for at, _ in orders if held - 3 < at < held + 60]
    gap, last = max((b - a, a) for a, b in zip(near, near[1:]) if a < held + 0.2 and b > held - 0.2)
    start = last - BEFORE
    counts = {who: [0] * int(LONG / EACH) for who in ("old", "new")}
    for at, who in orders:
        if start <= at < start + LONG:
            counts[who][int((at - start) / EACH)] += 1
    log = [(0, "Nobody gets in any more, and the old server holds still"), *more(gap, lambda at: at - last)]
    return {**counts, "total": sum(who == "old" and at < start + LONG for at, who in orders), "over": round(BEFORE + gap, 2), "gap": round(gap, 1),
            "log": [[round(BEFORE + at, 2), f"+{at:.1f} s", words] for at, words in log]}


def first(lines, kind, words, after=0):
    return next(at for at, what, line in lines if at > after and what == kind and words in line)


def land(gap, since):
    steps = {step: float(n) for step, n in re.findall(r"([a-z][a-z ]*) ([\d.]+)", next(line for _, _, line in words if "in seconds:" in line).split(":")[1])}
    blocks = steps["copy"] + steps["fence"] + steps["last blocks"]
    disk = blocks + steps["plug"] + steps["reach"] + steps["fit"]
    return [(blocks, "The last blocks arrive, and the disk goes to the waiting server"), (disk, "The disk is fitted. The server’s own programs start"),
            (gap, "Everything runs. Only now the old server goes silent for good")]


words, broken = said("words"), said("broken")
typed, killed = first(broken, ">", "around"), first(broken, "!", "killed")
landed = replay("words", first(words, "|", "the old server is held"), land)
runs = {
    "land": landed | {"lands": True},
    "kill": replay("broken", killed, lambda gap, since: [(since(killed), "Touchdown is killed"), (gap, "A watchdog on the old server lets it go on")]),
    "off": replay("broken", typed, lambda gap, since: [(since(typed), "You call it off"), (gap, "The old server goes on, and the new one is thrown away")]),
}
(pathlib.Path(__file__).parent / "replays.json").write_text(json.dumps({"from": folder.name, "runs": runs}, ensure_ascii=False, separators=(",", ":")) + "\n")
assert all(BEFORE <= line[0] <= run["over"] for run in runs.values() for line in run["log"]), "something is told that was not in the pause"
for name, run in runs.items():
    print(name, run["gap"], "s without service;", sum(run["old"]), "orders by the old server,", sum(run["new"]), "by the new one;", *(f"\n  {line[1]} {line[2]}" for line in run["log"]))

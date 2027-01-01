"""Collects what every test run wrote down, those that failed too, into tests.json for the page with all tests: the runs on
GitHub, and those on our own machines, which are in `results`.
collect.py FOLDER   In FOLDER is what was fetched before, so that only what is new is fetched. Needs `gh`, signed in."""
import collections
import concurrent.futures
import json
import pathlib
import re
import subprocess
import sys

REPO, HERE = "Pavilion-devs/touchdown", pathlib.Path(__file__).parent
folder = pathlib.Path(sys.argv[1])
MOST = 2_000_000  # bytes. What is larger was built, and holds no results
# What went wrong when a kill did not end as it should, and what became of it.
MENDED = {
    "it is said to be unsure, and serves": "The server lost its power just before it was held. It served again, which was right, but said that it did not know whether it may. Now it knows.",
    "settle: ": "The landing had gone well. But the agent ends old connections then, and one of them was the one by which we asked how it had ended. It spares that one now.",
    "the new server should serve, and '' does": "The new server had been switched off just after the landing. Nothing was lost, and the old one rightly stayed closed. But `touchdown settle` said that the new one serves. The first time it had not looked at whether that one runs, and the second time that one was still on its way to being off. Now it goes by what the machine is wanted to be, and starts it again.",
    "touchdown does not end": "The receiver’s machine was gone, and something in between still answered for it. The old server served all the time, but Touchdown waited for more than two minutes and said nothing. Now it says so, and goes around.",
}
# The same for other checks: which test, how what it said begins, and what became of it. What a test says at its end, "not all of it went well", is about the one before.
FOUND = [
    (r"follow-.*-busy", ("no following: ", "why it no longer follows: "), "PostgreSQL keeps some of its log until its next checkpoint anyway, and we took that for log that is kept for the new server. So a busy one seemed too far behind, and would have landed the ordinary way. That part isn't counted any more."),
    (r"follow-(debian|ubuntu)-[\d.]+$", "no following: ", "The first try. PostgreSQL would not let go of its log as we told it to, so it would have landed the ordinary way. It is told so in another way now."),
    (r"follow-.*-late", "the new server: active", "The landing had gone well. The test looked at its end for a note on the new server that it writes only when it is run in another way. It writes it here too now."),
    (r"follow-", "the new server: active", "The landing had gone well. The test looked for leftovers of the following before the new server had cleared them away, which takes it twelve seconds. It waits for that now."),
    (r"follow-around", "it should go around: ", "The receiver could not be reached any more in the middle of a landing. The old server served, but the agent tried for two minutes to reach it, as it does while it copies. In a landing it gives up after ten seconds now."),
    (r"follow-kills", "round 1, receiver after 17 ms: ", "The receiver was gone right as the landing began. The old server served, but the agent tried for two minutes to reach it, as it does while it copies. In a landing it gives up after ten seconds now."),
    (r"follow-around", "1 slots, and these machines: ", "Nothing was wrong. The test expected two machines, and there have to be three: the receiver, the one that fits the copy, and the new server. It counts them by name now."),
    (r"follow-", "the service that starts early", "The test had not begun yet. It asked the old server's PostgreSQL something right after starting it again, and that wasn't up yet. It waits for it now."),
    (r"follow-kills", "round 12, touchdown after 1409 ms: ", "The new server served, with every order. But `touchdown settle`, asked right after the kill, said that it knew of none. On a slow disk Virtax was still writing which machine the server is, and settle had looked for that just before, and for its older mark just after. Asked again it was right. It looks once more now."),
    (r"settle$", ("marked while it was stopped: ",), "The test expected too much. The machine got the mark of the server just after it had been stopped for good, so it served nobody, and the old server went on alone, as it should. The test takes both ends now."),
    (r"settle$", ("settle: ", "the old server was taken back, ", "the old server serves again, "), "This ran with the version before the mistake was mended, on purpose, to see that the test finds it. In the half second in which Virtax writes which machine the server is, settle found none, and with --take-back it let the old one serve again."),
    (r"follow-", "after another start nobody is served", "The landing had gone well, with every order. But when the new server restarted itself later, it could not find its way back. Virtax keeps the memory of a machine that restarts itself, and its firmware believes one byte there, which any program may have written. Touchdown has Linux leave that page alone now. docs/ENGINEERING.md tells how we found it, and that our first answer was wrong."),
    (r"forks-2$", "1 of 100 were not served", "We don't know why. One of 100 who came to the old address while copies of the new server ran got no answer, and the test didn't keep what they got instead. None of the copies had taken an order. It keeps that now, and nine more times all 100 were served."),
    (r"reboot-", "with 1 left there it is not back", "The test expected too much. What Virtax's firmware does with a 1 in that byte depends on what else is in the memory, and this time it hung. Touchdown has Linux leave that page alone now, so that nothing gets there."),
    (r"reboot-", "a program gets it: ", "The test's own program took so much memory that the kernel ended it, so it couldn't say whether it got that page. It leaves some now."),
    (r"stuck-", "the rehearsal does not pass: ", "The serial port was stuck on purpose, and Touchdown would not land, which is right but not good enough. By that port the copy says how it is, and now the kernel's log says it if the port does not."),
    (r"starts-", "round 11: the landing", "Nothing was wrong with the landing. The copy in the rehearsal before it had taken 95 s to start, so Touchdown left the old server alone. docs/ENGINEERING.md tells of these slow starts."),
    (r"follow-debian-13-late", ("it landed the other way: ", '{"again_seconds":60,"event":"not_following","why":"/var/lib/apt/listchanges'), "Touchdown was right. A new Debian 13 goes through its packages once, at the first full hour, and then changes its own settings. So the following ended, and it landed the ordinary way, with every order. The test server has that behind it from the start now, as any other has."),
    (r"refused", "the rehearsal without an image: ", "This was the test: Virtax 0.1.29 remembers the registry's answer for five minutes, so it still got the image. The test waits for that now."),
]
# In these two runs e2fsck said "No such file or directory while trying to open /dev/loop2p1", as their logs show, and looked at nothing.
UNOPENED = {52048666166, 52333736025}
OF_NOTHING = "e3b0c44298fc1c14"  # how the hash of no data starts


def gh(*words):
    return subprocess.run(["gh", *words], check=True, capture_output=True, text=True, timeout=60).stdout


def listed(path, key, fields):
    out = gh("api", "--paginate", f"repos/{REPO}/actions/{path}?per_page=100", "--jq", f".{key}[]|{{{fields}}}")
    return [json.loads(line) for line in out.splitlines()]


def fetch(artifact):
    to = folder / f"{artifact['run']}-{artifact['name']}"
    if not to.exists():
        subprocess.run(["gh", "run", "download", str(artifact["run"]), "-R", REPO, "-n", artifact["name"], "-D", str(to)], capture_output=True)


runs = {run["id"]: run for run in listed("runs", "workflow_runs", "id, name, at: .created_at, commit: .head_sha, end: .conclusion")}
wanted = [a for a in listed("artifacts", "artifacts", "name, gone: .expired, size: .size_in_bytes, run: .workflow_run.id") if not a["gone"] and a["size"] < MOST]
with concurrent.futures.ThreadPoolExecutor(8) as many:
    list(many.map(fetch, wanted))

tests, count, own = [], collections.Counter(), HERE.parent / "results"
for file in sorted(folder.glob("*/**/results.txt")) + sorted(own.glob("*/**/results.txt")):
    top = own if own in file.parents else folder
    number, name = file.relative_to(top).parts[0].split("-", 1)
    if top == own:
        at = f"{number[:4]}-{number[4:6]}-{number[6:11]}:{number[11:13]}:00Z"
        where, name = name.split("-", 1)
        run = {"at": at, "commit": "", "name": where}
    else:
        run = runs.get(int(number))
    if not run or run["name"] == "land a server yourself":  # somebody tried it out, which is no test
        continue
    # As the clients saw it. Touchdown's own count begins when it closes the old server and ends when the new one is open, which is less.
    checks, pauses = [], [float(found) for found in re.findall(r"clients went ([\d.]+) s without an order", file.read_text(errors="replace"))]
    for line in file.read_text(errors="replace").splitlines():
        # Tests that look at several systems write the system's name in front.
        found = re.match(r"(?:([a-z]+-[\d.]+): )?(ok   |FAILED:) *(.*)", line)
        if found:
            what, well = found[3][:400], found[2] != "FAILED:"
            # Our first test of a copy could not read either disk once, and took that for the same. It compares the files since.
            if OF_NOTHING in what:
                what, well = f"this check compared nothing, as neither disk could be read, and passed: {what}", False
            if top == folder and int(number) == 52335448158 and what.startswith("the rehearsal without an image"):
                why_not = "This was the test: it made the registry unreachable half a minute after a download, and Virtax still got the image. It waits for two minutes now."
            else:
                why_not = None
            unopened = top == folder and int(number) in UNOPENED and what.endswith("partition 1 has errors")
            if unopened:
                what = f"this copy was not checked, as there was no device for it for a moment, and the test said: {what}"
            why = "This was the test, and says nothing about the copy. It does not need such a device any more." if unopened else why_not or next((why for end, why in MENDED.items() if not well and re.match(r"round \d+, \w+ after \d+ ms: ", what) and what.endswith(end)), None)
            why = next((why for test, begins, why in FOUND if not well and re.match(test, name) and what.startswith(begins)), why)
            checks.append({"ok": well, "what": what, **({"on": found[1]} if found[1] else {}), **({"mended": why} if why else {})})
            count[checks[-1]["ok"]] += 1
    part = "/".join(file.relative_to(top).parts[1:-1])
    kills = [line.split(" ", 1)[1] for line in (file.parent / "rounds.txt").read_text().splitlines()] if (file.parent / "rounds.txt").exists() else []
    # What was found out about a test later, in words. Its results stay as they were written.
    note = " ".join((file.parent / "correction.txt").read_text().split()) if (file.parent / "correction.txt").exists() else ""
    tests.append({**({"run": int(number)} if top == folder else {}), "of": run["name"], "at": run["at"], "commit": run["commit"][:7], "name": name, **({"part": part} if part else {}), "checks": checks, **({"pauses": pauses} if pauses else {}), **({"kills": kills} if kills else {}), **({"note": note} if note else {})})
tests.sort(key=lambda test: (test["at"], test["name"], test.get("part", "")), reverse=True)
(HERE / "tests.json").write_text(json.dumps(tests, ensure_ascii=False, separators=(",", ":")))
print(f"{len(runs)} runs, {len(tests)} tests, {count[True]} checks passed and {count[False]} failed; {sum(not t['checks'] for t in tests)} tests without any")

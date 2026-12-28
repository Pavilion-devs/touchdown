"""Puts the tables into README.md and TESTS.md, out of tests.json, which collect.py made. So no number in them was typed by anybody.
table.py [SINCE]   The pauses are only of landings since then, which are those of this version (2026-12-27T21:32)."""
import json
import pathlib
import re
import sys

SINCE = sys.argv[1] if len(sys.argv) > 1 else "2026-12-27T21:32"
tests = json.loads((pathlib.Path(__file__).parent / "tests.json").read_text())
checks = [(test, check) for test in tests for check in test["checks"]]


def those(words):
    """Checks whose words match, those that went well and those that did not, and what the pattern found in them."""
    return [(test, check["ok"], found) for test, check in checks if (found := re.search(words, check["what"]))]


# One landing may be in the results of two tests of the same run.
landings = {(test.get("run", test["at"]), found[1]) for test, ok, found in those(r"^all (\d+) orders that the old server confirmed are on the new") if ok}
lost = those(r"[1-9]\d* confirmed orders are lost|[1-9]\d* numbers were given twice")
orders = sum(int(number) for _, number in landings)
def kills(virtax):
    """The kills that ended as they should, those that did not, and how many went well since."""
    where = [test for test in tests if ("virtax-kills" in test["name"]) == virtax]
    ended = [(test["at"], line) for test in where for line in test.get("kills", [])]
    # The old server lost its power, and nobody served until a person decided. The test took that for right, but Touchdown could have known.
    waited = [(at, line) for at, line in ended if virtax and re.match(r"power .*: lost$", line)]
    well = [one for one in ended if one not in waited]
    wrong = waited + [(test["at"], check["mended"]) for test in where for check in test["checks"] if not check["ok"] and check["what"].startswith("round ")]
    return len(well), len(wrong), sum(at > max(wrong)[0] for at, _ in well)


agents, virtax = kills(False), kills(True)
assert (agents[1], virtax[1]) == (4, 5), "another kill went wrong, and the words below do not tell of it"
same = [ok for _, ok, _ in those(r"^landing: .* (?:are|is) the same: |^this check compared nothing")]
cuts = [ok for _, ok, _ in those(r"the copy starts, has all \d+ confirmed orders, database sound")]
clean = [ok for _, ok, _ in those(r"^cut \d+: both filesystems clean, all confirmed writes there")]
unopened = those(r"^this copy was not checked")
assert len(unopened) == 2 and not those(r"^cut \d+: .*has errors"), "a copy had errors, or was not checked, and the words below do not tell of it"
rows = [
    ("A server lands on real Virtax while eight clients order without a pause", f"{len(landings)} landings", f"{orders:,} confirmed orders, {len(lost) or 'none'} lost, no number given twice"),
    ("Something is killed at a random moment of a landing: our program on the old server, its watchdog, the connection, the receiver, or the server's power", f"{agents[0] + agents[1]:,} kills",
     f"{agents[0]:,} times exactly one server had the say, with every confirmed order. After a loss of power that is told by a person. Four early ones showed two mistakes: a server that served said that it did not know, and our question how it had ended got no answer. Since both are mended, {agents[2]:,} in a row were right"),
    ("The same with a whole landing on real Virtax, and the new machine too", f"{virtax[0] + virtax[1]} kills",
     f"{virtax[0]} times the same. Once the receiver was gone, and Touchdown waited for it for over two minutes without a word, while the old server served. Twice the new server had been switched off right after the landing, and Touchdown said that it serves. Twice the old server lost its power, and nobody served until a person decided, although Touchdown could have known. " + (f"Since all three are mended, {virtax[2]} in a row were right" if virtax[2] > 1 else "All three are mended")),
    ("The copy is compared with the disk byte by byte, while programs had written to it as fast as they could", f"{len(same)} times", f"{sum(same)} the same, {len(same) - sum(same)} not compared because of a mistake in our first test"),
    ("A copy is taken in the middle of all that, and checked", f"{len(clean) + len(cuts)} copies", f"All file systems clean, all confirmed writes there. {len(cuts)} of them were started, with a sound database. 2 more could not be checked, because of a mistake in our test"),
]
measured = ["| What | How often | How it ended |", "| - | - | - |", *("| " + " | ".join(row) + " |" for row in rows)]

KINDS = [("Debian 12", r"^(rehearse|words-debian-12|agent-debian-12|old-address-debian-12$|kills)"), ("Debian 13", r"^(old-address|pause|words)-debian-13"), ("Ubuntu 22.04", r"^(old-address|pause)-ubuntu-22.04"),
         ("Ubuntu 24.04", r"^(old-address|pause)-ubuntu-24.04(?!-lvm)"), ("Ubuntu 26.04", r"^(old-address|pause|words)-ubuntu-26.04"), ("Ubuntu Server 24.04 with LVM, as its own installer makes it", r"^(lvm|old-address-ubuntu-24.04-lvm)"), ("Debian 12, the shop in containers", r"^old-address-debian-12-docker"), ("The company's server", r"^company"), ("40 GiB, of which 10 MiB are written each second", r"^big-disk"), ("64 GiB, of which 22 MiB are written each second", r"^big-64"), ("A rented server at a hosting company in Amsterdam, over the internet", r"^internet")]
longest = {}  # for each kind and place: all its pauses
pauses = ["| | At GitHub | At boxd, in a machine inside a machine inside a machine |", "| - | - | - |"]
for name, which in KINDS:
    found = {True: set(), False: set()}
    for test in tests:
        # A short pause counts for nothing if something else went wrong.
        if re.search(which, test["name"]) and test["at"] >= SINCE and all(check["ok"] for check in test["checks"]):
            found["run" in test].update(test.get("pauses", []))
    longest |= {(name, where): found[where] for where in found if found[where]}
    if found[True] | found[False]:
        pauses.append(f"| {name} | " + " | ".join(", ".join(f"{pause:.1f}" for pause in sorted(found[where])) + (" s" if found[where] else "") for where in (True, False)) + " |")

INTERNET, BUSY = KINDS[-1][0], KINDS[-2][0]
github = set().union(*(found for (_, where), found in longest.items() if where))
rented = set().union(*(found for (name, where), found in longest.items() if not where and name not in (INTERNET, BUSY)))
far = [(test, int(found[1])) for test in tests if test["name"].startswith("internet") and all(check["ok"] for check in test["checks"]) for check in test["checks"] if (found := re.search(r"^all (\d+) orders that the old", check["what"]))]
between = lambda pauses: f"{min(pauses):.1f} to {max(pauses):.1f} s"
results = ["| What | Result |", "|---|---|", *(f"| {what} | {how} |" for what, how in [
    ("Orders", f"**None lost** of {orders:,} confirmed ones in {len(landings)} landings on real Virtax, and no number given twice. Eight clients order all the time." if not lost else f"{len(lost)} times orders were lost"),
    ("Pause", f"The clients go **{between(github)}** without an order on GitHub's runners. On our rented test machine, where Virtax runs in a machine inside a machine inside a machine, it's {between(rented)}."),
    ("The worst pause", f"**{max(longest[BUSY, False]):.1f} s**, for a server that writes about as fast as its line can carry. Touchdown says so before it holds such a server."),
    ("Over the internet", f"A rented server in Amsterdam landed in Frankfurt {['no times', 'once', 'twice', 'three times'][len(far)]}: **{between(longest[INTERNET, False])}**, and none of {sum(number for _, number in far):,} confirmed orders lost."),
    ("Killed on real Virtax", f"**{virtax[0]} of {virtax[0] + virtax[1]}** kills at a random moment ended right, the last {virtax[2]} in a row. The {virtax[1]} others showed three mistakes, all mended."),
    ("Killed in the lab", f"**{agents[0]:,} of {agents[0] + agents[1]:,}** ended right, the last {agents[2]:,} in a row. There the copy goes to a plain disk, so a round is quicker."),
    ("The copy", f"**{sum(same)} of {len(same)}** comparisons, byte by byte and with programs writing all the time, found it the same. The other one compared nothing, because of a mistake in our first test."),
    ("Everything", f"{len(tests)} test runs, {sum(check['ok'] for _, check in checks):,} checks passed and {sum(not check['ok'] for _, check in checks)} failed. Those are [there too](https://usetouchdown.xyz/tests/)."),
])]
assert len(same) - sum(same) == 1

for file, name, table in ("README.md", "results", results), ("TESTS.md", "measured", measured), ("TESTS.md", "pauses", pauses):
    file = pathlib.Path(__file__).parent.parent / file
    text, put = re.subn(rf"(<!-- {name} -->\n).*?(<!-- end -->)", lambda at: at[1] + "\n".join(table) + "\n" + at[2], file.read_text(), flags=re.S)
    assert put == 1, f"{file.name} has {put} places for the table {name}"
    print("\n".join(table) + "\n")
    file.write_text(text)

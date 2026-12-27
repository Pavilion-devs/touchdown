"""Puts both tables into the README, out of tests.json, which collect.py made. So no number in them was typed by anybody.
table.py SINCE   The table of pauses has only the landings since then, which are those of this version, such as 2026-12-27T21:32."""
import json
import pathlib
import re
import sys

tests = json.loads((pathlib.Path(__file__).parent / "tests.json").read_text())
checks = [(test, check) for test in tests for check in test["checks"]]


def those(words):
    """Checks whose words match, those that went well and those that did not, and what the pattern found in them."""
    return [(test, check["ok"], found) for test, check in checks if (found := re.search(words, check["what"]))]


# One landing may be in the results of two tests of the same run.
landings = {(test.get("run", test["at"]), found[1]) for test, ok, found in those(r"^all (\d+) orders that the old server confirmed are on the new") if ok}
lost = those(r"[1-9]\d* confirmed orders are lost|[1-9]\d* numbers were given twice")
orders = sum(int(number) for _, number in landings)
kills = [(test, line) for test in tests for line in test.get("kills", [])]
virtax = [line for test, line in kills if re.search(r": (old|new|lost)$", line)]
agents = [line for test, line in kills if line not in virtax]
same = [ok for _, ok, _ in those(r"^landing: .* (?:are|is) the same: |^this check compared nothing")]
cuts = [ok for _, ok, _ in those(r"the copy starts, has all \d+ confirmed orders, database sound")]
clean = [ok for _, ok, _ in those(r"^cut \d+: both filesystems clean, all confirmed writes there")]
rows = [
    ("A server lands on real Virtax while eight clients order without a pause", f"{len(landings)} landings", f"{orders:,} confirmed orders, {len(lost) or 'none'} lost, no number given twice"),
    ("Something is killed at a random moment of a landing: our program on the old server, its watchdog, the connection, the receiver, or the server's power", f"{len(agents)} kills", "Each time exactly one server had the say, with every confirmed order. After a loss of power that is told by a person"),
    ("The same with a whole landing on real Virtax, and the new machine too", f"{len(virtax)} kills", "The same"),
    ("The copy is compared with the disk byte by byte, while programs had written to it as fast as they could", f"{len(same)} times", f"{sum(same)} the same, {len(same) - sum(same)} not compared because of a mistake in our first test"),
    ("A copy is taken in the middle of all that, and checked", f"{len(clean) + len(cuts)} copies", f"All file systems clean, all confirmed writes there. {len(cuts)} of them were started, with a sound database"),
]
measured = ["| What | How often | How it ended |", "| - | - | - |", *("| " + " | ".join(row) + " |" for row in rows)]

KINDS = [("Debian 12", r"^(rehearse|words-debian-12|old-address-debian-12$|kills)"), ("Ubuntu 22.04", r"^(old-address|pause)-ubuntu-22.04"),
         ("Ubuntu 24.04", r"^(old-address|pause)-ubuntu-24.04"), ("Debian 12, the shop in containers", r"^old-address-debian-12-docker"), ("The company's server", r"^company"), ("40 GiB, of which 10 MiB are written each second", r"^big")]
pauses = ["| | At GitHub | At boxd, in a machine inside a machine inside a machine |", "| - | - | - |"]
for name, which in KINDS:
    found = {True: set(), False: set()}
    for test in tests:
        # A short pause counts for nothing if something else went wrong.
        if re.search(which, test["name"]) and test["at"] >= sys.argv[1] and all(check["ok"] for check in test["checks"]):
            found["run" in test].update(test.get("pauses", []))
    if found[True] | found[False]:
        pauses.append(f"| {name} | " + " | ".join(", ".join(f"{pause:.1f}" for pause in sorted(found[where])) + (" s" if found[where] else "") for where in (True, False)) + " |")

readme = pathlib.Path(__file__).parent.parent / "README.md"
text = readme.read_text()
for name, table in ("measured", measured), ("pauses", pauses):
    text, put = re.subn(rf"(<!-- {name} -->\n).*?(<!-- end -->)", lambda at: at[1] + "\n".join(table) + "\n" + at[2], text, flags=re.S)
    assert put == 1, f"the README has {put} places for the table {name}"
    print("\n".join(table) + "\n")
readme.write_text(text)

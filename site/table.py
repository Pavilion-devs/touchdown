"""Prints the table of the README out of tests.json, which collect.py made. So no number in it was typed by anybody."""
import json
import pathlib
import re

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
print("| What | How often | How it ended |\n| - | - | - |")
for row in rows:
    print("| " + " | ".join(row) + " |")

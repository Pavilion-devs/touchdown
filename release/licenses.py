"""Prints the licences of all that is built into the programs of the download.   licenses.py TARGET [CARGO_WORDS...]

It asks cargo what is linked for this target, so tools and tests are not in it. A text that several libraries share is there once."""
import collections
import json
import pathlib
import subprocess
import sys

TARGET, WORDS = sys.argv[1], sys.argv[2:]
top = pathlib.Path(__file__).resolve().parent.parent


def linked(folder):
    """What the packages of this folder are linked with, and what that is linked with."""
    said = json.loads(subprocess.run(["cargo", *WORDS, "metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET], cwd=folder, check=True, capture_output=True).stdout)
    ours, all_, needs = set(said["workspace_members"]), {one["id"]: one for one in said["packages"]}, {one["id"]: one["deps"] for one in said["resolve"]["nodes"]}
    seen, todo = set(), list(ours)
    while todo:
        one = todo.pop()
        if one not in seen:
            seen.add(one)
            # `None` is what is linked. The others are for building and testing.
            todo += [need["pkg"] for need in needs[one] if any(kind["kind"] is None for kind in need["dep_kinds"])]
    return [all_[one] for one in seen - ours]


texts, without = collections.defaultdict(list), []
found = {(one["name"], one["version"]): one for one in linked(top) + linked(top / "agent/ebpf")}
for (name, version), one in sorted(found.items()):
    title = f"{name} {version}, {one['license']}" + (f", {one['repository']}" if one["repository"] else "")
    files = sorted(file for file in pathlib.Path(one["manifest_path"]).parent.iterdir()
                   if file.is_file() and file.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")))
    for file in files:
        texts[file.read_text(errors="replace").strip()].append(title)
    if not files:
        without.append(title)

print(f"The {len(found)} libraries that are built into Touchdown's programs. Rust's standard library is in them too, which we use under the Apache License,\n"
      "Version 2.0, whose text is in LICENSE (https://github.com/rust-lang/rust/blob/master/COPYRIGHT), and musl, whose licence is at the end.\n")
if without:
    print("These come without a text of their own, and say only which licence they are under:\n\n" + "\n".join(f"- {title}" for title in without) + "\n")
for text, titles in sorted(texts.items(), key=lambda item: item[1]):
    print("=" * 100 + "\n" + "\n".join(f"- {title}" for title in dict.fromkeys(titles)) + "\n\n" + text + "\n")
print(f"{len(found)} libraries, {len(texts)} texts, {len(without)} without one", file=sys.stderr)

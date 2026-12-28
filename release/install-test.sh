#!/usr/bin/env bash
# Tries install.sh with an archive of this computer's kind, in homes that are empty, and with what can go wrong.   install-test.sh ARCHIVE
set -uo pipefail
A=$(realpath "$1"); I=$(cd "$(dirname "$0")" && pwd)/install.sh; W=$(mktemp -d); trap 'rm -rf "$W"' EXIT; N=$(basename "$A"); mkdir "$W/good" "$W/bad" "$W/none"
hash(){ if command -v sha256sum > /dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi; }
cp "$A" "$W/good/$N"; hash "$A" > "$W/good/$N.sha256"; cp "$W/good/"* "$W/bad/"; echo x >> "$W/bad/$N"
fail(){ echo "FAILED: $*"; cat "$W/said"; exit 1; }
run(){ # shell home files [script]: as `curl | sh` does it. The shell can be several words
  mkdir -p "$W/$2"; env -i HOME="$W/$2" PATH=/usr/bin:/bin:/usr/sbin:/sbin TOUCHDOWN_FROM="file://$W/$3" $1 < "${4:-$I}" > "$W/said" 2>&1; }
kept(){ echo $(($(ls "$W/$1/.local/share/touchdown" | wc -l))); }
works(){ [ "$(HOME="$W/$1" XDG_STATE_HOME= "$W/$1/.local/bin/touchdown" moves)" = "no agent began a move on this computer" ]; }
shells=(sh); for shell in dash bash "zsh --emulate sh" "busybox sh"; do command -v ${shell%% *} > /dev/null && shells+=("$shell"); done
for shell in "${shells[@]}"; do
  home="home of $shell"; run "$shell" "$home" good || fail "$shell: it does not install"; works "$home" || fail "$shell: it does not run"
  mkdir -p "$W/$home/.local/share/touchdown/notes"; echo mine > "$W/$home/.local/share/touchdown/notes/mine"
  first=$(readlink "$W/$home/.local/bin/touchdown")
  for _ in 1 2 3; do run "$shell" "$home" good || fail "$shell: it does not renew what is there"; done; works "$home" || fail "$shell: it does not run once renewed"
  [ "$(cat "$W/$home/.local/share/touchdown/notes/mine")" = mine ] || fail "$shell: something that is not from here is gone"
  [ "$(kept "$home")" = 3 ] && [ ! -e "$first" ] || fail "$shell: not just this one, the one before, and what is not from here are left"
done
# Through the link it finds its other parts, and so gets as far as the server.
"$W/$home/.local/bin/touchdown" check nobody@127.0.0.1 --ssh false > "$W/said" 2>&1; grep -q 'nobody@127.0.0.1\|connection to it ended' "$W/said" || fail "it does not find its parts"
# One that is there goes on when another cannot be installed, and one that runs keeps its files when it is renewed.
run sh "$home" bad && fail "it installs what has another hash over one that works"; works "$home" || fail "after a failed one, the one before does not run"
at=$(readlink "$W/$home/.local/bin/touchdown"); run sh "$home" good; [ -e "$at" ] || fail "the one that may still run is gone"
nothing(){ [ ! -e "$W/$1/.local/bin/touchdown" ] && [ ! -L "$W/$1/.local/bin/touchdown" ] && [ -z "$(ls -A "$W/$1/.local/share/touchdown" 2> /dev/null)" ] || fail "$1: something is installed"; }
run sh hash bad && fail "it installs what has another hash"; grep -q 'not what its hash says' "$W/said" || fail "it does not say why"; nothing hash
run sh missing none && fail "it installs what is not there"; nothing missing
# It may break off anywhere on its way here.
for bytes in 300 900 1500 2100 2700 3300 $(($(wc -c < "$I") - 11)); do head -c "$bytes" "$I" > "$W/half.sh"; run sh "half$bytes" good "$W/half.sh"; nothing "half$bytes"; done
mkdir -p "$W/own/.local/bin"; echo mine > "$W/own/.local/bin/touchdown"; run sh own good && fail "it writes over a program that is not from here"
[ "$(cat "$W/own/.local/bin/touchdown")" = mine ] || fail "a program that is not from here is gone"
mkdir -p "$W/link/.local/bin"; ln -s /elsewhere "$W/link/.local/bin/touchdown"; run sh link good && fail "it writes over a link that is not from here"
[ -z "$(find "$W" -name '.touchdown.*')" ] || fail "something is left in ~/.local/bin"
echo "PASSED: install.sh"

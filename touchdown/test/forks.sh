#!/usr/bin/env bash
# Lands a server, and then starts ten more from one moment of it, with its memory.   forks.sh BIN_DIR OUT_DIR [HOW_MANY]
# With `touchdown fork`. Its old host could do nothing of the kind. None of the ten starts anew: each goes on where the server was at that moment, and
# is a server of its own from then on. Meanwhile people order from the server that landed.
# So many servers are promised more memory than a small machine has, so the cluster has to allow it: OVERCOMMIT=2.0 gate/install.sh
MANY=${3:-10}; . "$(dirname "$0")/common.sh"
old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 virtio-blk-pci \
  "user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22,hostfwd=tcp:203.0.113.2:80-:80"
shop; clients; approach shop --open 80 --open 22; PORT=$(at 22); PORT=${PORT##*:}; echo "http://$(at 80)/" > "$W/new-url"
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"
echo land >&3; E=$(event landed 200) || fail "the landing"; steps "$E"; wait $T || fail "touchdown did not end well"; flows 200 || fail "nobody is served by the new server"; judge
S=$(vx machine list --label touchdown-server=shop --json | jq -r '[.. | .id? // empty][0]'); WAS=$(new 'cat /proc/sys/kernel/random/boot_id')

# From one time to another, by our clock: the longest that people went without an order, and how long after the first it began. Only once
# they are served again, as a time without orders that is not over yet cannot be seen.
gap(){ flows 1200 || { echo "no end of the time"; return; }; python3 -c 'import re, sys
since, until = map(float, sys.argv[2:]); t = sorted(float(at) for at in re.findall(r"^([\d.]+) (?:old|new) \d+$", open(sys.argv[1]).read(), re.M))
longest, began = max((b - a, a) for a, b in zip(t, t[1:]) if b > since and a < until); print("%.1f s, from %.1f s after that began" % (longest, began - since))' "${3:-$O/clients.txt}" "$1" "$2"; }
# An order waits for the disk, which is busy with the server's memory then. A page that needs no disk is not there only while the server
# itself stands still. It is asked for 20 times a second.
in_world python3 -c 'import sys, time, http.client
at, port = sys.argv[1].split(":")
while True:
    try:
        ask = http.client.HTTPConnection(at, int(port), timeout=1); ask.request("GET", "/"); ask.getresponse().read(); print("%.3f new 0" % time.time(), flush=True)
    except OSError: pass
    time.sleep(.05)' "$(at 80)" > "$O/looks.txt" 2> /dev/null &
sleep 1
AT=$(tail -400 "$O/clients.txt" | awk '$2 == "new" { print $3 }' | sort -n | tail -1); THERE=$(new "cd /; su postgres -c \"psql -qAtc 'select count(*) from orders where id <= $AT'\"")
began=$(now); "$BIN/touchdown" fork shop --copies "$MANY" --open 80 --open 22 --json > "$O/forks.txt" 2> "$O/fork.err" & FORK=$!
one(){ # number: writes down when it ran, when it took its first order, and who it is
  local line p q first who; for _ in $(seq 3000); do line=$(grep "\"name\":\"shop-fork-$1\"" "$O/forks.txt") && break; sleep .1; done
  at(){ jq -r ".open[] | select(.port == $1) | .at" <<< "$line"; }; p=$(at 80); q=$(at 22)
  for _ in $(seq 120); do FIRST=$(in_world curl -s -m 1 -X POST "http://$p/") && [ -n "$FIRST" ] && break; done; first=$(since "$began")
  # So many at once are slow on a small machine, and ssh may give up. The question is asked again then.
  for _ in 1 2 3 4 5; do who=$(in_world ssh $KEY -p "${q##*:}" root@203.0.113.1 "cat /proc/sys/kernel/random/boot_id; cd /; su postgres -c \"psql -qAtc 'select count(*) from orders where id <= $AT'\"" | tr '\n' ' ') && [ "$(wc -w <<< "$who")" = 2 ] && break; done; echo "$(of "$line" seconds) $first $FIRST $who" > "$O/fork-$1.txt"; }
all=; for n in $(seq "$MANY"); do one "$n" & all="$all $!"; done; wait $FORK || fail "touchdown fork: $(tail -2 "$O/forks.txt" "$O/fork.err")"; wait $all
took=$(jq -r 'select(.event == "captured") | .seconds' "$O/forks.txt"); kept=$(echo "$began + $took" | bc); took=$(printf %.1f "$took")
say "      one moment of the server was kept after $took s. The longest that its people went without an order meanwhile: $(gap "$began" "$kept")"
say "      and without a page that needs no disk: $(gap "$began" "$kept" "$O/looks.txt")"
say "      while the $MANY copies started, without an order: $(gap "$kept" "$(now)")"
cat "$O"/fork-*.txt | awk -v was="$WAS" -v there="$THERE" -v many="$MANY" '$4 == was && $5 == there { good++; if ($1 > ran) ran = $1; if ($2 > first) first = $2 } END { printf "      the last of them ran after %.1f s, and took its first order after %.1f s, both with the time for that moment\n", ran, first; exit good != many }' | tee -a "$R"
[ "${PIPESTATUS[1]}" = 0 ] && ok "$MANY copies were made of that one moment. Each goes on where the server was, without a start, has all $THERE orders up to then, and takes orders of its own" || bad "not all $MANY are as the server was ($WAS, $THERE orders): $(cat "$O"/fork-*.txt; tail -3 "$O/fork.err")"
flows && [ "$(new 'cat /proc/sys/kernel/random/boot_id')" = "$WAS" ] && ok "the server itself goes on serving" || bad "the server itself does not serve any more"

say "== a copy has the server's keys, and must not be taken for it"
q=$(jq -r 'select(.name == "shop-fork-1") | .open[] | select(.port == 22) | .at' "$O/forks.txt"); fork(){ in_world ssh $KEY -p "${q##*:}" root@203.0.113.1 "$@"; }
fork "ping -c 2 -W 2 $OLD_AT > /dev/null 2>&1 || curl -s -m 3 http://203.0.113.1 > /dev/null 2>&1 || ping -c 2 -W 2 1.1.1.1 > /dev/null 2>&1; echo \$?" > "$O/out.txt"; [ "$(cat "$O/out.txt")" = 1 ] && ok "it reaches nobody: not the old server, not the cluster and not the internet" || bad "a copy reaches somebody: $(cat "$O/out.txt")"
BEFORE=$(fork "cd /; su postgres -c \"psql -qAtc 'select count(*) from orders'\""); others=0 same=0; for _ in $(seq 100); do S=$(in_world curl -sS -m 5 -o /dev/null -D - -w 'took %{time_total} s: %{errormsg}' "http://$OLD_AT/" -d '' 2>&1 | tr -d '\r'); grep -q '^X-From: ' <<< "$S" && same=$((same + 1)) || { others=$((others + 1)); echo "$(now) visit $((same + others)): $S" >> "$O/unserved.txt"; }; done
AFTER=$(fork "cd /; su postgres -c \"psql -qAtc 'select count(*) from orders'\"")
[ $same = 100 ] && [ "$BEFORE" = "$AFTER" ] && ok "100 of 100 who come to the old address are served, and none of their orders lands in a copy" || bad "$others of 100 were not served, and the copy went from $BEFORE to $AFTER orders: $(tr '\n' ' ' < "$O/unserved.txt" | cut -c1-300)"
MORE=$("$BIN/touchdown" fork shop --json 2>&1); grep -q "already" <<< "$MORE" && ok "more copies are only made once these are gone" || bad "it should not make more: $MORE"
t=$(now); "$BIN/touchdown" fork shop --end > "$O/end.txt" 2>&1 || bad "ending them: $(cat "$O/end.txt")"; LEFT=$(for what in machine port network disk point; do vx $what list --label touchdown-fork=shop --json | jq '.. | .id? // empty'; done | wc -l)
[ "$LEFT" = 0 ] && flows && [ "$(new 'cat /proc/sys/kernel/random/boot_id')" = "$WAS" ] && ok "$(cat "$O/end.txt") $(since "$t") s later, nothing of them is left, and the server serves" || bad "$LEFT things are left, or the server does not serve: $(cat "$O/end.txt")"
end

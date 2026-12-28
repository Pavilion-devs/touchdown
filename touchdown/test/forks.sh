#!/usr/bin/env bash
# Lands a server, and then starts ten more from one moment of it, with its memory.   forks.sh BIN_DIR OUT_DIR [HOW_MANY]
# Its old host could do nothing of the kind. None of the ten starts anew: each goes on where the server was at that moment, and
# is a server of its own from then on. Meanwhile people order from the server that landed.
# So many servers are promised more memory than a small machine has, so the cluster has to allow it: OVERCOMMIT=2.0 gate/install.sh
MANY=${3:-10}; . "$(dirname "$0")/common.sh"
old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 virtio-blk-pci \
  "user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22,hostfwd=tcp:203.0.113.2:80-:80"
shop; clients; approach shop --open 80 --open 22; PORT=$(at 22); PORT=${PORT##*:}; echo "http://$(at 80)/" > "$W/new-url"
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"
echo land >&3; E=$(event landed 200) || fail "the landing"; steps "$E"; wait $T || fail "touchdown did not end well"; flows 200 || fail "nobody is served by the new server"; judge
S=$(vx machine list --label touchdown-server=shop --json | jq -r '[.. | .id? // empty][0]'); WAS=$(new 'cat /proc/sys/kernel/random/boot_id')

began=$(now); P=$(vx machine capture "$S" --name shop-now --json 2>> "$O/vx.err" | id) || fail "capturing the server"; vx point wait "$P" > /dev/null 2>&1; say "      the server was captured in $(since "$began") s"
# since when, by our clock: the longest time without an order from then on, and how long after that moment it began. Only once people are
# served again, as a time without orders that is not over yet cannot be seen.
gap(){ flows 1200 || { echo "no end of the time"; return; }; python3 -c 'import re, sys
since = float(sys.argv[2]); t = sorted(float(at) for at in re.findall(r"^([\d.]+) (?:old|new) \d+$", open(sys.argv[1]).read(), re.M))
longest, began = max((b - a, a) for a, b in zip(t, t[1:]) if b > since); print("%.1f s, from %.1f s after that began" % (longest, began - since))' "$O/clients.txt" "$1"; }
say "      the longest that its people went without an order meanwhile: $(gap "$began")"
part(){ vx point get "$P" --json | jq -r ".disks[] | select(.name == \"$1\") | .disk"; }; BOOT=$(part boot) ROOT=$(part root)
one(){ # number: starts one, and writes down when it ran, when it took its first order, and who it is
  local a b r n m p q x; a=$(now); b=$(vx disk copy "$BOOT" --name "fork-$1" --json | id); r=$(vx disk copy "$ROOT" --name "fork-$1" --json | id); n=$(vx network create --name "fork-$1" --json | id)
  m=$(vx machine create "$b" --point "$P" --block "root=$r" --net "main=$n" --egress main=none --name "fork-$1" --wait --json | id) || return; x=$(since "$a")
  p=$(vx port allocate ports tcp --to "$m:main:80" --json | jq -r .port); q=$(vx port allocate ports tcp --to "$m:main:22" --json | jq -r .port)
  for _ in $(seq 120); do FIRST=$(in_world curl -s -m 1 -X POST "http://203.0.113.1:$p/") && [ -n "$FIRST" ] && break; done
  local first who; first=$(since "$a")
  # So many at once are slow on a small machine, and ssh may give up. The question is asked again then.
  for _ in 1 2 3 4 5; do who=$(in_world ssh $KEY -p "$q" root@203.0.113.1 "cat /proc/sys/kernel/random/boot_id; cd /; su postgres -c \"psql -qAtc 'select count(*) from orders where id <= $AT'\"" | tr '\n' ' ') && [ "$(wc -w <<< "$who")" = 2 ] && break; done; echo "$x $first $FIRST $who" > "$O/fork-$1.txt"; }
AT=$(tail -400 "$O/clients.txt" | awk -v t="$began" '$1 < t && $2 == "new" { print $3 }' | sort -n | tail -1); THERE=$(new "cd /; su postgres -c \"psql -qAtc 'select count(*) from orders where id <= $AT'\""); began=$(now)
all=; for n in $(seq "$MANY"); do one "$n" 2>> "$O/vx.err" & all="$all $!"; done; wait $all; took=$(since "$began")
say "      the longest that the people of the first one went without an order while the $MANY started: $(gap "$began")"
cat "$O"/fork-*.txt | awk -v was="$WAS" -v there="$THERE" -v many="$MANY" '$4 == was && $5 == there { good++; if ($1 > ran) ran = $1; if ($2 > first) first = $2 } END { print "      the last of them ran after " ran " s, and took its first order after " first " s"; exit good != many }' | tee -a "$R"
[ "${PIPESTATUS[1]}" = 0 ] && ok "$MANY servers were made of that one moment in $took s. Each goes on where it was, without a start, has all $THERE orders up to then, and takes orders of its own" || bad "not all $MANY are as the server was ($WAS, $THERE orders): $(cat "$O"/fork-*.txt; tail -3 "$O/vx.err")"
flows && [ "$(new 'cat /proc/sys/kernel/random/boot_id')" = "$WAS" ] && ok "the server itself goes on serving" || bad "the server itself does not serve any more"
end

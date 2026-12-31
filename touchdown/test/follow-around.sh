#!/usr/bin/env bash
# Landings that do not come to pass, though the new server's database follows, and then one that does.   follow-around.sh BIN_DIR OUT_DIR
# Clients order from the outside all the time. The old server has to serve them after each of the first, with nothing left on it, and
# the move goes on by itself, with another new server that follows.
. "$(dirname "$0")/common.sh"
old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 virtio-blk-pci "user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22,hostfwd=tcp:203.0.113.2:80-:80"
shop; clients
slots(){ echo 'select count(*) from pg_replication_slots' | old 'cd /; su postgres -c "psql -qAt"'; }
follows(){ E=$(event following 300 "$1") || fail "the new one does not follow: $(tail -3 "$O/events.txt")"; }
rehearsed(){ echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"; }
went(){ E=$(event went_around "$1" "$2") || fail "it should go around: $(tail -3 "$O/events.txt")"; flows || fail "the old server serves nobody"; say "      it went around $(since "$t") s later: $(of "$E" why | cut -c1-200)"; }

say "== told to stop while the new server starts"
approach first --follow; rehearsed; event starts_to_follow 60 > /dev/null || fail "no new server starts"; sleep 3; t=$(now); echo stop >&3; wait $T || fail "touchdown did not end well"; took=$(since "$t")
[ "$(left first)" = 0 ] && [ "${took%.*}" -lt 60 ] && ok "all is gone from Virtax $took s later" || fail "after $took s $(left first) things are left: $(vx machine list; vx disk list; vx network list)"
[ -z "$(traces)" ] && [ "$(slots)" = 0 ] && ok "nothing is left on the old server" || fail "something is left on the old server: $(traces), $(slots) slots"

say "== told to go around as the landing begins"
approach shop --open 80 --open 22 --pause 20 --follow; echo "http://$(at 80)/" > "$W/new-url"; PORT=$(at 22); PORT=${PORT##*:}
rehearsed; follows 1; sleep 2; t=$(now); echo land >&3; event landing 30 > /dev/null || fail "the landing"; echo around >&3; went 60 1
follows 2; [ "$(slots)" = 1 ] && [ "$(vx machine list --label touchdown=shop --json | jq '[.. | objects | select(.name? == "shop")] | length')" = 1 ] && ok "another new server follows, and the first one is gone, with what the old one kept for it" || fail "$(slots) slots, and these machines: $(vx machine list)"

say "== the receiver cannot be reached any more in the middle of a landing"
RX=$(grep -o '"receiver":"[^"]*"' "$O/events.txt" | head -1 | grep -o '[0-9]*"$' | tr -d '"'); line(){ in_world iptables "$1" OUTPUT -d 203.0.113.1 -p tcp --dport "$RX" -j DROP; }
sleep 2; HELD=$(grep -c '"event":"holding"' "$O/events.txt"); t=$(now); echo land >&3; event landing 30 2 > /dev/null || fail "the landing"; line -I; went 90 2; line -D
say "      the old server was held for that: $([ "$(grep -c '"event":"holding"' "$O/events.txt")" -gt "$HELD" ] && echo yes || echo no, as it was noticed before)"
WAITED=$(grep -E '^[0-9]+\.[0-9]+ ' "$O/clients.txt" | cut -d' ' -f1 | sort -n | awk -v from="${t%.*}" '$1 > from { if (last && $1 - last > most) most = $1 - last; last = $1 } END { printf "%.1f", most }')
[ "${WAITED%.*}" -lt 25 ] && ok "the old server serves, and nobody was served for $WAITED s at the most" || bad "nobody was served for $WAITED s"; [ -z "$(traces)" ] || fail "something is left on the old server: $(traces)"
follows 3; ok "as the line is back, another new server follows, $(since "$t") s after that landing began"

say "== and now it lands"
sleep 2; echo land >&3; E=$(event landed 200) || fail "the landing"; steps "$E"; [ "$(of "$E" steps.take_over_ms)" != null ] && ok "the database that followed took over" || bad "it landed the other way"
event way_on 60 > /dev/null || fail "nobody is passed on"; wait $T || fail "touchdown did not end well"; flows 200 || fail "nobody is served"; judge
[ "$(new "cd /; su postgres -c \"psql -qAtc 'select count(*) from pg_replication_slots'\"")" = 0 ] && ok "the new server has no slot of the old one's" || bad "a slot is left on the new server"
end

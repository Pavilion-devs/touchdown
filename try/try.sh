#!/usr/bin/env bash
# An old server that people order from, which is copied, rehearsed, and landed on Virtax when somebody presses a button on the page.
# try.sh BIN_DIR OUT_DIR   The page is server.py, which looks at the files in OUT_DIR. ready.sh says in OUT_DIR/ready when Virtax is there.
O=$(realpath "$2"); stage(){ echo "$(date +%s.%N) $1 ${2:-}" >> "$O/stages.txt"; }
. "$(dirname "$0")/../touchdown/test/common.sh" 2> /dev/null # Virtax and what it says of itself are not there yet
fail(){ stage failed; say "FAILED: $*"; tail -5 "$O/events.txt" "$O/touchdown.err" 2> /dev/null | cut -c1-300; sleep 90; exit 1; }
WAIT=1500 AGAIN=600 MOST=3600 # seconds that it waits for the first press, and for the next one or for somebody to look around, and in all
pressed(){ sed -n "$1p" "$O/pressed.txt" 2> /dev/null; }
who(){ street curl -s -m 5 -o /dev/null -D - "http://$OLD_AT/" -d '' | tr -d '\r' | sed -n 's/^X-Start: //p'; }
told(){ cat "$O/clients.txt" "$O/visitors.txt" 2> /dev/null; } # all that the customers and those at the page were told
there(){ # new|old: the orders that this one has
  for _ in $(seq 5); do $1 "cd /; su postgres -c \"psql -qAtc 'select id from orders'\"" > "$O/there.txt" && return; sleep 1; done; fail "the $1 server does not say which orders it has"; }

stage server; own_address debian-12; old_server "$URL" virtio-blk-pci "$CARD"; shop; clients; WAS=$(who); [ -n "$WAS" ] || fail "the old server does not say who it is"
stage open "{\"start\": \"$WAS\"}"; until [ -s "$O/ready" ]; do sleep .5; done; [ "$(cat "$O/ready")" = 0 ] || fail "Virtax is not there"; . "$HOME/virtax-one/env"

flight=0 press=0 landed=
copy(){ flight=$((flight + 1)); N=shop$flight; stage copying; approach "$N" --open 80 --open 22 --pause 60; PORT=$(at 22); PORT=${PORT##*:}
  stage rehearsing; echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"; stage ready "$(jq -c '{seconds: .up_seconds, changes}' <<< "$E")"; }
arrived(){ flows 400 || fail "nobody who comes to the old address is served"
  there new; told > "$O/told.txt"; python3 "$TESTS/judge.py" "$O/told.txt" "$O/there.txt" > "$O/judged.txt" && well=true || well=false; say "$(cat "$O/judged.txt")"; landed=yes
  stage checked "{\"well\": $well, \"orders\": $(grep -c ' old ' "$O/told.txt"), \"start\": \"$(who)\", \"machine\": \"$(vx machine list --label "touchdown-server=$N" --json | jq -r '[.. | .id? // empty][0] // empty')\"}"; }
went_on(){ sleep 1; stage went_on
  S=$(tm settle "root@$OLD_AT" --name "$N" 2> "$O/settle.err" | grep '"settled"'); case $(of "${S:-{\}}" server) in new) stage landed; arrived; return;; old) ;; *) fail "it does not settle: $S $(cat "$O/settle.err")";; esac
  [ -z "$(traces)" ] && [ "$(left "$N")" = 0 ] || fail "something is left: $(traces), and $(left "$N") things on Virtax"
  told | grep -v "^#" | cut -d ' ' -f 3 | sort -u > "$O/told.txt"; there old; lost=$(sort -u "$O/there.txt" | comm -23 "$O/told.txt" - | wc -l); [ "$lost" = 0 ] || fail "$lost orders are lost"
  stage settled "{\"orders\": $(wc -l < "$O/told.txt")}"; say "killed in the middle of a landing. The old server went on, and has all $(wc -l < "$O/told.txt") orders"; sleep 8; copy; }
land(){ stage landing; echo land >&3; event waiting 300 > /dev/null || fail "the new server does not start"; event holding 120 > /dev/null || fail "the old server is not held"; stage held
  if [ "$1" = kill ]; then sleep 1.5; kill -9 "$T"; stage killed; flows 1200 || fail "nobody is served after that"; went_on; return; fi
  E=$(event landed 200) || fail "the landing"; stage landed; steps "$E"; wait "$T"; arrived; }
copy; until=$((SECONDS + WAIT))
# As long as somebody orders it does not end.
used(){ local at; at=$(stat -c %Y "$O/visitors.txt" 2> /dev/null) && [ $(($(date +%s) - at)) -lt 300 ]; }
# The time for the first press begins when there is a link. Without one the run presses the buttons itself (alone.py), and is over when that is.
while [ $SECONDS -lt $MOST ] && [ ! -e "$O/alone" ] && { [ $SECONDS -lt $until ] || used; }; do
  [ -s "$O/link/link" ] || until=$((SECONDS + WAIT))
  what=$(pressed $((press + 1))); [ -n "$what" ] || { sleep .2; continue; }; press=$((press + 1)); [ -n "$landed" ] || land "$what"
  [ $((until - SECONDS)) -ge $AGAIN ] && [ -z "$landed" ] || until=$((SECONDS + AGAIN))
done
stage closed; say "$([ -n "$landed" ] && echo landed || echo "nobody landed it")"; sleep 20

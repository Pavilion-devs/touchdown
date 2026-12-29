#!/usr/bin/env bash
# Sets up an old server that people order from, copies it, and lands it on Virtax when somebody presses a button on the page.
# try.sh BIN_DIR OUT_DIR   The page is server.py, which looks at the files in OUT_DIR. It needs what the tests need: see common.sh.
O=$(realpath "$2"); stage(){ echo "$(date +%s.%N) $1 ${2:-}" >> "$O/stages.txt"; }
. "$(dirname "$0")/../touchdown/test/common.sh"
TESTS=$(dirname "$0")/../touchdown/test
fail(){ stage failed; say "FAILED: $*"; tail -5 "$O/events.txt" "$O/touchdown.err" 2> /dev/null | cut -c1-300; sleep 90; exit 1; }
LONGEST=1500 # seconds that it waits for somebody to press something
pressed(){ sed -n "$1p" "$O/pressed.txt" 2> /dev/null; }

stage server; own_address debian-12; old_server "$URL" virtio-blk-pci "$CARD"; shop
# clients() is written for the tests' folder.
clients(){ : > "$O/clients.txt"; for _ in $(seq 100); do folk bash -c "exec 3<> /dev/tcp/$OLD_AT/80" 2> /dev/null && break; sleep .1; done
  for _ in $(seq 8); do folk python3 "$TESTS/client.py" "http://$OLD_AT/" "$W/new-url" "$PATIENCE" >> "$O/clients.txt" 2>> "$O/clients.err" & done; for _ in $(seq 50); do sleep .2; [ "$(served)" -gt 20 ] && return; done; fail "no orders come in"; }
there(){ # new|old: the orders that this one has
  for _ in $(seq 5); do $1 "cd /; su postgres -c \"psql -qAtc 'select id from orders'\"" > "$O/there.txt" && return; sleep 1; done; fail "the $1 server does not say which orders it has"; }
clients; WAS=$(street curl -s -m 5 -o /dev/null -D - "http://$OLD_AT/" -d '' | tr -d '\r' | sed -n 's/^X-Start: //p'); [ -n "$WAS" ] || fail "the old server does not say who it is"

flight=0 press=0 landed=
copy(){ flight=$((flight + 1)); N=shop$flight; tries=0; stage copying "{\"start\": \"$WAS\"}"; approach "$N" --open 80 --open 22 --pause 60; PORT=$(at 22); PORT=${PORT##*:}; stage ready; }
rehearse(){ stage rehearsing; echo rehearse >&3; tries=$((tries + 1)); E=$(event rehearsed 500 "$tries") || fail "the rehearsal"; stage rehearsed "$(jq -c '{passed, found, seconds: .up_seconds, changes}' <<< "$E")"; }
land(){ # [kill]: with it, Touchdown is killed while the old server is held
  stage landing; echo land >&3; event waiting 300 > /dev/null || fail "the new server does not start"; event holding 120 > /dev/null || fail "the old server is not held"; stage held
  if [ "${1:-}" = kill ]; then sleep .5; kill -9 "$T"; stage killed; flows 1200 || fail "nobody is served after that"; sleep 1; stage went_on
    S=$(tm settle "root@$OLD_AT" --name "$N" 2> "$O/settle.err" | grep '"settled"'); [ "$(of "${S:-{\}}" server)" = old ] || fail "it does not settle: $S $(cat "$O/settle.err")"
    [ -z "$(traces)" ] && [ "$(left "$N")" = 0 ] || fail "something is left: $(traces), and $(left "$N") things on Virtax"
    grep -v "^#" "$O/clients.txt" | cut -d ' ' -f 3 | sort -u > "$O/told.txt"; there old; lost=$(sort -u "$O/there.txt" | comm -23 "$O/told.txt" - | wc -l)
    [ "$lost" = 0 ] || fail "$lost orders are lost"; stage settled "{\"orders\": $(wc -l < "$O/told.txt")}"; say "killed in the middle of a landing. The old server went on, and has all $(wc -l < "$O/told.txt") orders"; sleep 8; copy; return; fi
  E=$(event landed 200) || fail "the landing"; stage landed "$(jq -c '{pause_ms}' <<< "$E")"; steps "$E"; wait "$T"; flows 400 || fail "nobody who comes to the old address is served"
  there new; python3 "$TESTS/judge.py" "$O/clients.txt" "$O/there.txt" > "$O/judged.txt" && stage checked "{\"well\": true}" || stage checked "{\"well\": false}"; say "$(cat "$O/judged.txt")"; landed=yes; }
copy; until=$((SECONDS + LONGEST))
while [ $SECONDS -lt $until ]; do
  what=$(pressed $((press + 1))); [ -n "$what" ] || { sleep .2; continue; }; press=$((press + 1)); [ -z "$landed" ] || continue
  case $what in rehearse) rehearse;; land) land;; kill) land kill;; esac
  [ $((until - SECONDS)) -ge 600 ] && [ -z "$landed" ] || until=$((SECONDS + 600)) # to go on, or to look around
done
stage closed; say "$([ -n "$landed" ] && echo landed || echo "nobody landed it")"; sleep 20

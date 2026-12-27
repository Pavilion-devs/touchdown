#!/usr/bin/env bash
# Measures how long nobody is served, and what that is spent on.   pause.sh BIN_DIR OUT_DIR WAY...
# Lands the same server on real Virtax once for each WAY, under load, and has the old one take over again in between:
#   plain         as it is
#   busy          PostgreSQL has 300 MB in its log that it has not written out, all of which it has to go through as it starts
#   busy+before   the same, and it is told to write that out right before
. "$(dirname "$0")/common.sh"
WAYS=("${@:3}")
old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 virtio-blk-pci "user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22,hostfwd=tcp:203.0.113.2:80-:80"
shop; i=0
for way in "${WAYS[@]}"; do
  i=$((i + 1)); N=m$i; clients; approach $N --open 80 --open 22; echo "http://$(at 80)/" > "$W/new-url"; PORT=$(at 22); PORT=${PORT##*:}
  echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"; U=$(of "$E" up_seconds)
  [[ $way == busy* ]] && old 'cd /; su postgres -c "psql -q -c \"drop table if exists junk\" -c checkpoint -c \"create table junk as select repeat(md5(i::text), 30) from generate_series(1, 300000) i\""'
  [[ $way == *before* ]] && echo "before su postgres -c 'psql -qc checkpoint'" >&3
  echo land >&3; E=$(event landed 200) || fail "the landing"; wait $T || fail "touchdown did not end well"; flows 200 || fail "nobody is served"
  say "== $way (up $(printf %.1f "$U") s in the rehearsal, which waited longest for $(jq -r 'select(.event == "rehearsed") | .waits_for | map("\(.name) \(.seconds*10|round/10) s") | join(", ")' "$O/events.txt"))"; steps "$E"
  say "      of fit: $(jq -r '.fitting | map("\(.name) \(.seconds*100|round/100)") | join(", ")' <<< "$E") s"; judge; jq -c "{way: \"$way\", pause_ms, steps, fitting}" <<< "$E" >> "$O/pauses.jsonl"
  new 'systemd-analyze; systemd-analyze blame | head -30; systemd-analyze critical-chain orders.service; tail -n 40 /var/log/postgresql/*.log; journalctl -b -o short-monotonic --no-pager' > "$O/$i-$way.txt" 2>&1
  sudo pkill -f test/client.py; rm "$W/new-url"; M=$(of "$E" machine); vx machine stop "$M" --force --wait > /dev/null; vx machine remove "$M" --disks all > /dev/null
  S=$(tm settle root@203.0.113.2 --name $N --take-back) && [ "$(of "$S" server)" = old ] || fail "taking back: $S"; mv "$O/events.txt" "$O/events-$i.txt"
done
say "$(jq -rs 'group_by(.way)[]|"      \(.[0].way): \(map(.pause_ms/100|round/10)|sort|map(tostring)|join(", ")) s, of that for the start \(map(.steps.start_ms/100|round/10)|sort|map(tostring)|join(", ")) s"' "$O/pauses.jsonl")"
end

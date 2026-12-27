#!/usr/bin/env bash
# Measures how long nobody is served, and what that is spent on.   pause.sh BIN_DIR OUT_DIR WAY...
# Lands the same server on real Virtax once for each WAY, under load, and has the old one take over again in between:
#   plain         as it is
#   checkpoint    PostgreSQL writes out what it has right before, so that it has little to recover
#   cpus=NUMBER   the new server has so many processors
. "$(dirname "$0")/common.sh"
WAYS=("${@:3}")
old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 virtio-blk-pci "user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22,hostfwd=tcp:203.0.113.2:80-:80"
shop; old 'cat /proc/cmdline; nproc; free -m; su postgres -c "psql -c \"show log_checkpoints\""' > "$O/old.txt" 2>&1
unit(){ # name, when, for whom: a unit in the copy that writes down what the machine has done so far
  printf "printf '[Unit]\\\\nDefaultDependencies=no\\\\n%s\\\\n[Service]\\\\nType=oneshot\\\\nExecStart=/bin/sh -c \"mkdir -p /run/m; tail -vn +1 /proc/uptime /proc/diskstats /proc/stat /proc/vmstat /proc/pressure/* > /run/m/%s\"\\\\n[Install]\\\\nWantedBy=%s\\\\n' > /etc/systemd/system/m-%s.service; systemctl enable -q m-%s.service" "$2" "$1" "$3" "$1" "$1"; }
i=0
for way in "${WAYS[@]}"; do
  i=$((i + 1)); N=m$i; more=(); [[ $way == cpus=* ]] && more=(--cpus "${way#cpus=}")
  clients; approach $N --open 80 --open 22 "${more[@]}"; echo "http://$(at 80)/" > "$W/new-url"; PORT=$(at 22); PORT=${PORT##*:}
  echo "fix $(unit first Before=local-fs-pre.target sysinit.target)" >&3; echo "fix $(unit basic After=basic.target multi-user.target)" >&3; echo "fix $(unit last After=orders.service multi-user.target)" >&3
  echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"; U=$(of "$E" up_seconds)
  [[ $way == *checkpoint* ]] && old 'cd /; su postgres -c "psql -qc checkpoint"'
  echo land >&3; E=$(event landed 200) || fail "the landing"; wait $T || fail "touchdown did not end well"; flows 200 || fail "nobody is served"
  say "== $way (up $(printf %.1f "$U") s in the rehearsal)"; steps "$E"; judge; jq -c "{way: \"$way\", pause_ms, steps}" <<< "$E" >> "$O/pauses.jsonl"
  sleep 6; new 'systemd-analyze; systemd-analyze blame | head -30; systemd-analyze critical-chain orders.service; tail -n 40 /var/log/postgresql/*.log; tail -vn +1 /run/m/*; journalctl -b -o short-monotonic --no-pager' > "$O/$i-$way.txt" 2>&1
  sudo pkill -f test/client.py; rm "$W/new-url"; M=$(of "$E" machine); vx machine stop "$M" --force --wait > /dev/null; vx machine remove "$M" --disks all > /dev/null
  S=$(tm settle root@203.0.113.2 --name $N --take-back) && [ "$(of "$S" server)" = old ] || fail "taking back: $S"; mv "$O/events.txt" "$O/events-$i.txt"
done
say "$(jq -rs 'group_by(.way)[]|"      \(.[0].way): \(map(.pause_ms/100|round/10)|sort|map(tostring)|join(", ")) s, of that for the start \(map(.steps.start_ms/100|round/10)|sort|map(tostring)|join(", ")) s"' "$O/pauses.jsonl")"
end

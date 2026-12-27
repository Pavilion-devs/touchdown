#!/usr/bin/env bash
# Rehearses the landing of a stubborn server on real Virtax until it passes, and lands.   rehearse.sh BIN_DIR OUT_DIR
# The server runs Debian 12, starts by BIOS from a SATA disk, has a fixed address and a mount whose disk is gone, a start-up image
# with no drivers but its own, a program that uses the old address only, and two that somebody started by hand. Orders come in
# all the time. Nobody changes anything to help it move, but for what the first rehearsal says. The clients know the public ports
# of the new server beforehand, as people would by its name, and nobody tells them when it has landed.
. "$(dirname "$0")/common.sh"
H=$(cd "$(dirname "$0")/../.." && pwd); OLD=192.0.2.10; MAC=52:54:00:ab:cd:ef
tell(){ jq -r '(.changes // [])[] | "        changed: " + .' <<< "$1" | tee -a "$R"; jq -r '(.found // [])[] | (if .bad then "        bad:     " else "        note:    " end) + .what' <<< "$1" | tee -a "$R"; jq -r 'select(.why) | "        " + .why' <<< "$1" | tee -a "$R"
  say "      prepared in $(of "$1" prepare_seconds | xargs printf %.1f) s$(jq -r 'select(.up_seconds) | ", and it had all that the old server has \(.up_seconds*10|round/10) s after it got its disk"' <<< "$1")$(jq -r '(.waits_for // []) | if . == [] then "" else ". It waited longest for " + (map("\(.name) \(.seconds*10|round/10) s") | join(", ")) end' <<< "$1")"; }

old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-generic-amd64.qcow2 ide-hd \
  "user,net=192.0.2.0/24,host=192.0.2.2,dns=192.0.2.3,dhcpstart=$OLD,hostfwd=tcp:203.0.113.2:2222-$OLD:22,hostfwd=tcp:203.0.113.2:80-$OLD:80,hostfwd=tcp:203.0.113.2:8080-$OLD:8080,model=e1000,mac=$MAC"
old bash -s debian-12 $OLD $MAC < "$H/fitter/test/stubborn.sh" > "$O/prepare.txt" 2>&1 || { tail -20 "$O/prepare.txt"; fail "making the server stubborn"; }
shop
C=$("$BIN/touchdown" check root@203.0.113.2 --ssh "ssh $KEY -p 2222" --parts "$BIN") || fail "touchdown check"; say "      touchdown check: $C"
say "== the old server: Debian 12, Linux $(old uname -r), $(old '[ -d /sys/firmware/efi ] && echo UEFI || echo BIOS'), $(old "ip -br -4 a | grep -v ^lo; grep -c virtio_blk <(lsinitramfs /boot/initrd.img-\$(uname -r))" | tr -s ' \n' ' ')virtio_blk in its start-up image"
clients; at=$(tail -1 "$O/clients.txt" | cut -d' ' -f3)
approach shop --open 22 --open 80 --open 8080 --check "cd /; [ \$(su postgres -c \"psql -qAtc 'select count(*) from orders where id = $at'\") = 1 ]" --check '[ "$(curl -s 192.0.2.10:8080)" = "the shop is open" ]' --before 'su postgres -c "psql -qc checkpoint"'
echo "http://$(at 80)/" > "$W/new-url"; PORT=$(at 22); PORT=${PORT##*:}; say "      the new server will be at $(at 80), and drops what arrives there until it has landed"

say "== first rehearsal"
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; tell "$E"
[ "$(of "$E" passed)" = false ] && [ "$(jq '[.found[] | select(.bad)] | length' <<< "$E")" = 2 ] && grep -q 'port 3000: python3 was started by hand' <<< "$E" && grep -q 'worker.service was started by hand' <<< "$E" \
  && ok "it fails, for the two things that somebody started by hand and nothing else" || fail "it should lack just those two: $E"
F=$(event rehearsing 1); ok "the old server's writes were held for $(ms "$F" frozen_ms) ms for that"; flows || fail "the old server stands still after a rehearsal"

say "== second rehearsal, after what the first one said was put right on the old server"
old "systemctl enable -q worker.service; pkill -f 'http.server 3000'; printf '[Service]\nExecStart=/usr/bin/python3 -m http.server 3000 --directory /srv/hand\n[Install]\nWantedBy=multi-user.target\n' > /etc/systemd/system/hand.service; systemctl enable -q --now hand.service"
echo 'fix echo rehearsed > /etc/motd' >&3; echo rehearse >&3; E=$(event rehearsed 500 2) || fail "the second rehearsal"; tell "$E"
[ "$(of "$E" passed)" = true ] && ok "it passes" || fail "it does not pass: $E"
grep -q 'ran `echo rehearsed > /etc/motd`' <<< "$E" && [ "$(old 'grep -c rehearsed /etc/motd')" = 0 ] && ok "a fix of the user's was made on the copy, and not on the old server" || fail "the fix"
flows && [ "$(old 'grep -c touchdown /etc/fstab /etc/netplan/* /etc/network/interfaces 2>/dev/null | grep -v :0; ls -d /etc/touchdown /usr/local/lib/touchdown 2>/dev/null; ls /dev/shm | grep touchdown')" = "" ] \
  && ok "the old server is as it was, and orders go on" || fail "something of the rehearsals is on the old server"

say "== the landing"
KEYS=$(old 'cat /etc/ssh/ssh_host_ed25519_key.pub'); n=$(served); echo land >&3; E=$(event landed 200) || fail "the landing"; steps "$E"
wait $T || fail "touchdown did not end well"; flows 200 || fail "nobody is served by the new server"; ok "the clients are served again, $(($(served) - n)) orders since the word to land"
[ "$(new 'cat /etc/ssh/ssh_host_ed25519_key.pub')" = "$KEYS" ] && [ "$(sudo ip netns exec world curl -s -m 5 "http://$(at 8080)/")" = "the shop is open" ] && [ "$(new cat /etc/motd)" = rehearsed ] && ok "it has the old one's keys, the fix, and the shop that knows the old address only" || bad "the new server is another one"
# Someone else on the outside. The real internet is not on the card that this cluster has for that.
sudo ip netns exec world python3 -m http.server 9100 --bind 203.0.113.2 --directory /usr/share/misc > /dev/null 2>&1 & sleep 1
new 'curl -s -m 5 -o /dev/null http://203.0.113.2:9100/' && ok "it reaches others, which the copies could not" || bad "it cannot reach others: $(new 'ip -4 route; curl -sS -m 5 -o /dev/null http://203.0.113.2:9100/' 2>&1)"
judge
[ "$(grep -c '"event":"before"' "$O/events.txt")" = 3 ] && ok "PostgreSQL wrote out what it had before each cut, in $(jq -r 'select(.event == "before") | .seconds*100|round/100' "$O/events.txt" | tr '\n' ' ')s" || bad "what is to run before a cut"
M=$(of "$E" machine); [ "$(left shop)" = 0 ] && [ "$(vx machine list --label touchdown-server=shop --json | jq -r '.. | .id? // empty')" = "$M" ] && [ "$(vx machine list --json | jq '[.. | .id? // empty] | length')" = 1 ] \
  && ok "on Virtax there is the new server, and nothing else of the move" || bad "$(left shop) things are left: $(vx machine list; vx disk list; vx network list)"
# Who answers at the old address says when it started, by the kernel's number for that.
led(){ local at; for _ in $(seq 40); do at=$(sudo ip netns exec world curl -s -m 3 -o /dev/null -D - http://203.0.113.2/ -d '' | tr -d '\r' | sed -n 's/^X-Start: //p'); [ -n "$at" ] && break; sleep .5; done; [ -n "$at" ] && [ "$at" = "$(new cat /proc/sys/kernel/random/boot_id)" ]; }
led && [ "$(sudo ip netns exec world curl -s -m 5 http://203.0.113.2:8080/)" = "the shop is open" ] && ok "who still comes to the old address gets to the new server, and to its shop" || bad "the old address does not lead to the new server"
[ "$(old 'hostname; [ -e /etc/touchdown-fence/committed ] && echo fenced' | tr '\n' ' ')" = "old-server fenced " ] && ok "the old one knows that it moved, and lets us in" || bad "the old server"
new 'systemd-analyze; systemd-analyze critical-chain orders.service; systemd-analyze blame | head -20; tail -n 30 /var/log/postgresql/*.log; journalctl -b -o short-monotonic -u touchdown-report -u orders -u postgresql@* -u ssh -u networking --no-pager' > "$O/start.txt" 2>&1 # where the time goes
[[ $(new 'journalctl -b --no-pager -u postgresql@15-main; systemctl show -P MainPID postgresql@15-main; head -1 /run/postgresql/15-main.pid') != *"not our child"* ]] && ok "systemd looks after PostgreSQL as on any server" || bad "systemd does not look after PostgreSQL: $(new 'journalctl -b --no-pager -u postgresql@15-main' | tail -5)"
# By itself the old server would not start again, moved or not: it waits for the disk that is gone.
old "sed -i '/0dead000/s/defaults/nofail,x-systemd.device-timeout=1s/' /etc/fstab; grep -q '0dead000.*nofail' /etc/fstab; sync" || bad "mending the old server's mount"
old 'systemctl reboot' 2>/dev/null &
restart(){ new 'systemctl reboot' 2>/dev/null; sleep 8; for _ in $(seq 120); do new true 2>/dev/null && break; sleep .5; done; }
# Twice, as the first time comes before it has said all that it had to, and it is to take away what was for that all the same.
restart; for _ in $(seq 90); do new '[ ! -e /etc/touchdown/fitter ]' 2>/dev/null && break; sleep 1; done; restart
[[ $(new cat /proc/cmdline) != *rdinit* ]] && flows 200 && [ "$(new 'ls -d /etc/touchdown/postgresql /etc/systemd/system/postgresql@.service.d 2>/dev/null; systemctl show -P ExecStart postgresql@15-main | grep -c pg_ctlcluster')" = 1 ] && ok "started again, the new server comes up by its own boot menu and serves, and what was only for the landing is gone: $(new 'ls /etc/touchdown | tr "\n" " "')" || bad "after a restart: $(new 'cat /proc/cmdline; systemctl --failed' 2>&1)"
for _ in $(seq 120); do old true 2>/dev/null && break; sleep .5; done; old true || bad "the old server did not come back"; led && ok "after a restart of both the old address still leads to the new server" || bad "after a restart the old address does not lead to the new server"
[ "$(old 'systemctl is-active touchdown-fence orders' | tr '\n' ' ')" = "active active " ] && ok "started again, the old one runs all it did, and serves nobody itself" || bad "the old server after a restart: $(old 'systemctl status touchdown-fence' 2>&1)"
judge
end

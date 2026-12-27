#!/usr/bin/env bash
# Rehearses the landing of a stubborn server on real Virtax, until it passes.   rehearse.sh BIN_DIR OUT_DIR
# The server runs Debian 12, starts by BIOS from a SATA disk, has a fixed address and a mount whose disk is gone, a start-up image
# with no drivers but its own, a program that uses the old address only, and two that somebody started by hand. Orders come in
# all the time. Nobody changes anything to help it move, but for what the first rehearsal says.
. "$(dirname "$0")/common.sh"
H=$(cd "$(dirname "$0")/../.." && pwd); OLD=192.0.2.10; MAC=52:54:00:ab:cd:ef
tell(){ jq -r '(.changes // [])[] | "        changed: " + .' <<< "$1" | tee -a "$R"; jq -r '(.found // [])[] | (if .bad then "        bad:     " else "        note:    " end) + .what' <<< "$1" | tee -a "$R"; jq -r 'select(.why) | "        " + .why' <<< "$1" | tee -a "$R"
  say "      fitted in $(of "$1" fit_seconds | xargs printf %.1f) s, and it had said what it sees $(of "$1" flight_seconds | xargs printf %.1f) s after asking for its machine"; }

old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-generic-amd64.qcow2 ide-hd \
  "user,net=192.0.2.0/24,host=192.0.2.2,dns=192.0.2.3,dhcpstart=$OLD,hostfwd=tcp:203.0.113.2:2222-$OLD:22,model=e1000,mac=$MAC"
old bash -s debian-12 $OLD $MAC < "$H/fitter/test/stubborn.sh" > "$O/prepare.txt" 2>&1 || { tail -20 "$O/prepare.txt"; fail "making the server stubborn"; }
C=$("$BIN/touchdown" check root@203.0.113.2 --ssh "ssh $KEY -p 2222" --parts "$BIN") || fail "touchdown check"; say "      touchdown check: $C"
say "== the old server: Debian 12, Linux $(old uname -r), $(old '[ -d /sys/firmware/efi ] && echo UEFI || echo BIOS'), $(old "ip -br -4 a | grep -v ^lo; grep -c virtio_blk <(lsinitramfs /boot/initrd.img-\$(uname -r))" | tr -s ' \n' ' ')virtio_blk in its start-up image"
orders; at=$(confirmed)
mkfifo "$W/orders"; "$BIN/touchdown" approach root@203.0.113.2 --name shop --ssh "ssh $KEY -p 2222" --from 203.0.113.2/32 --parts "$BIN" --json \
  --check "cd /; [ \$(su postgres -c \"psql -qAtc 'select count(*) from orders where id <= $at'\") = $at ]" --check '[ "$(curl -s 192.0.2.10:8080)" = "the shop is open" ]' \
  < "$W/orders" > "$O/events.txt" 2> "$O/touchdown.err" & T=$!
exec 3> "$W/orders"
E=$(event copied 400) || fail "first round"; say "      first round: $(($(of "$E" sent) >> 20)) MiB in $(printf %.1f "$(of "$E" seconds)") s"

say "== first rehearsal"
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; tell "$E"
[ "$(of "$E" passed)" = false ] && [ "$(jq '[.found[] | select(.bad)] | length' <<< "$E")" = 2 ] && grep -q 'port 3000: python3 was started by hand' <<< "$E" && grep -q 'worker.service was started by hand' <<< "$E" \
  && ok "it fails, for the two things that somebody started by hand and nothing else" || fail "it should lack just those two: $E"
F=$(event rehearsing 1); ok "the old server's writes were held for $(ms "$F" frozen_ms) ms for that"; moving || fail "the old server stands still after a rehearsal"

say "== second rehearsal, after what the first one said was put right on the old server"
old "systemctl enable -q worker.service; pkill -f 'http.server 3000'; printf '[Service]\nExecStart=/usr/bin/python3 -m http.server 3000 --directory /srv/hand\n[Install]\nWantedBy=multi-user.target\n' > /etc/systemd/system/hand.service; systemctl enable -q --now hand.service"
echo 'fix echo rehearsed > /etc/motd' >&3; echo rehearse >&3; E=$(event rehearsed 500 2) || fail "the second rehearsal"; tell "$E"
[ "$(of "$E" passed)" = true ] && ok "it passes" || fail "it does not pass: $E"
grep -q 'ran `echo rehearsed > /etc/motd`' <<< "$E" && [ "$(old 'grep -c rehearsed /etc/motd')" = 0 ] && ok "a fix of the user's was made on the copy, and not on the old server" || fail "the fix"
moving && [ "$(old 'grep -c touchdown /etc/fstab /etc/netplan/* /etc/network/interfaces 2>/dev/null | grep -v :0; ls -d /etc/touchdown /usr/local/lib/touchdown 2>/dev/null; ls /dev/shm | grep touchdown')" = "" ] \
  && ok "the old server is as it was, and orders go on" || fail "something of the rehearsals is on the old server"

say "== told to stop in the middle of a rehearsal"
echo rehearse >&3; event rehearsing 120 3 > /dev/null || fail "the third rehearsal"; sleep 12; t=$(now); echo stop >&3; wait $T || fail "touchdown did not end well"
[ "$(left shop)" = 0 ] && ok "all is gone from Virtax $(since "$t") s later" || fail "$(left shop) things are left: $(vx machine list; vx disk list; vx network list)"
say "PASSED"

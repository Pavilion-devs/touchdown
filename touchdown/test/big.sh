#!/usr/bin/env bash
# Lands a server with a big disk, much on it, and a program that writes all over it all the time.
# big.sh BIN_DIR OUT_DIR [GIB_OF_DISK] [GIB_ON_IT] [MIB_WRITTEN_EACH_SECOND] [MORE]
# With MORE, it first writes that many MiB each second, more than its line can carry, and must not be held for that.
# What was on it is compared by its hashes in the end, and what people ordered meanwhile as in the other tests.
SIZE=${3:-40} DATA=${4:-12} RATE=${5:-10} MORE=${6:-}; OLD_DISK=${SIZE}G FIRST=1200; . "$(dirname "$0")/common.sh"
old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 virtio-blk-pci \
  "user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22,hostfwd=tcp:203.0.113.2:80-:80"
shop
# Nothing of it can be packed or left out, and each part is another one.
old "set -e; mkdir -p /srv/data; cd /srv/data; for i in \$(seq $DATA); do head -c 1G /dev/zero | openssl enc -aes-128-ctr -K \$(printf '%032x' \$i) -iv 0 > part\$i 2> /dev/null; done; sync; sha256sum part* > sums" || fail "filling the disk"
old 'cat > /usr/local/bin/churn.py; printf "[Service]\nExecStart=/usr/bin/python3 /usr/local/bin/churn.py '"$RATE"'\nRestart=always\n[Install]\nWantedBy=multi-user.target\n" > /etc/systemd/system/churn.service; systemctl daemon-reload; systemctl enable -q --now churn.service' <<'PY' || fail "the program that writes"
"""Writes so many MiB each second to random places of a file of 2 GiB, and has each second's part on the disk before the next."""
import os
import random
import sys
import time

SIZE, PIECE, each = 2 << 30, 64 << 10, int(sys.argv[1]) * 16
file = os.open("/srv/churn", os.O_RDWR | os.O_CREAT, 0o600)
os.posix_fallocate(file, 0, SIZE)
while True:
    began = time.monotonic()
    for _ in range(each):
        os.pwrite(file, os.urandom(PIECE), random.randrange(SIZE // PIECE) * PIECE)
    os.fdatasync(file)
    time.sleep(max(0, 1 - (time.monotonic() - began)))
PY
written(){ old "awk '\$3 == \"vda\" { print int(\$10 / 2048) }' /proc/diskstats"; }; sleep 5; A=$(written); t=$(now); sleep 10; B=$(written)
say "== a disk of $SIZE GiB with $(old "df -BG --output=used / | tail -1 | tr -dc 0-9") GiB on it, to which $(((B - A) / 10)) MiB are written each second"

LIST=$(old "$TRACKS"); clients; approach shop --open 80 --open 22 ${MORE:+--pause 20}; echo "http://$(at 80)/" > "$W/new-url"; PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 1500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"
C=$(written); sleep 5; [ "$(written)" -gt $((C + RATE)) ] || fail "nothing is written any more"
if [ -n "$MORE" ]; then
  churn(){ old "sed -i 's/churn.py .*/churn.py $1/' /etc/systemd/system/churn.service && systemctl daemon-reload && systemctl restart churn"; }
  churn "$MORE" || fail "writing more"; sleep 10; echo land >&3; E=$(event went_around 900) || fail "it was not called off"; WHY=$(of "$E" why)
  [[ $WHY == *"as fast as its line"* ]] && ! grep -q '"event":"holding"' "$O/events.txt" || fail "it was called off, but not for that: $E"
  flows 200 || fail "the old server does not go on"; say "      $MORE MiB each second: $WHY"
  LONGEST=$(awk '/^[0-9]/ { if (last && $1 - last > most) most = $1 - last; last = $1 } END { printf "%.1f", most }' "$O/clients.txt"); [ "$(echo "$LONGEST < 3" | bc)" = 1 ] && ok "it was not held for a landing that would have taken too long. Meanwhile the clients never went longer than $LONGEST s without an order" || bad "the clients went $LONGEST s without an order"
  churn "$RATE" || fail "writing less"; sleep 5
fi
echo land >&3; E=$(event landed 900) || fail "the landing"; steps "$E"; wait $T || fail "touchdown did not end well"; flows 200 || fail "nobody is served by the new server"; LANDED=$SECONDS; judge; tracks "$LIST"
say "      $(jq -rs 'map(select(.event == "round")) | "\(length) rounds after the first one sent \((map(.sent) | add) / 1048576 | round) MiB of what had changed meanwhile"' "$O/events.txt")"
S=$(new 'cd /srv/data && sha256sum --quiet -c sums 2>&1 | tail -3; wc -l < sums'); [ "$S" = "$DATA" ] && ok "all $DATA GiB are on the new server as they were on the old one" || bad "what was on the disk is not the same: $S"
# The new server was asked for all of its data just now, with little memory, and once did not take a connection for five seconds.
for try in 1 2 3 4 5; do IS=$(new 'systemctl is-active churn.service; free -m >&2; nstat -az TcpExtListenDrops TcpExtListenOverflows TcpExtTCPReqQFullDrop >&2; dmesg | tail -5 >&2' 2> "$O/after.txt"); [ -n "$IS" ] && break; say "      it could not be asked: $(tail -1 "$O/after.txt")"; done
[ "$IS" = active ] && ok "the program that writes goes on there$([ $try = 1 ] || echo ", as the ${try}th question told us")" || bad "the program that writes does not run: ${IS:-nobody answers}"
# A list of connections that nobody asked for was full after 77 s, and then nearly all who came were dropped.
rate(){ awk -v from="$1" -v to="$2" '$2 == "new" { first = first ? first : $1; if ($1 - first >= from && $1 - first < to) n++ } END { printf "%.0f", n / (to - from) }' "$O/clients.txt"; }
while [ $((SECONDS - LANDED)) -lt 245 ]; do sleep 1; done; A=$(rate 5 35) B=$(rate 210 240); [ "$B" -gt $((A * 6 / 10)) ] && ok "four minutes after the landing it takes $B orders a second, and in the first half minute $A" || bad "four minutes after the landing it takes $B orders a second, and in the first half minute it took $A"
end

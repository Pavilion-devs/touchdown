#!/usr/bin/env bash
# What happens when a card gets its name just as systemd-networkd starts, on Debian 12, and that the fitter's remedy helps.   names.sh BIN_DIR OUT_DIR ROUNDS
# Each round does it twice with a card of its own, without and with the remedy. The moment follows from the last round: earlier if networkd
# saw the old name, later if not. So the rounds stay where it matters, which a start meets only now and then. And udev takes 0.2 s to be done
# with the new name, as it has a lot to do when a server starts.
. "$(dirname "$0")/common.sh"
old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 virtio-blk-pci "user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22"
old 'cat > /root/names.sh; chmod +x /root/names.sh' <<'INSIDE' || fail "names.sh"
#!/bin/bash
N=/etc/systemd/network; U=/etc/systemd/system/systemd-networkd.service.d; mkdir -p "$U"
printf '[Match]\nOriginalName=told0\n[Link]\nName=tnew0\n' > $N/00-00-test.link
printf '[Match]\nName=tnew0\n[Network]\nDHCP=ipv4\n' > $N/00-test.network
for f in /run/systemd/network/*.network; do mkdir -p "$N/${f##*/}.d"; printf '[Network]\nKeepConfiguration=yes\n' > "$N/${f##*/}.d/keep.conf"; done # we talk through that card
printf "[Unit]\nStartLimitIntervalSec=0\n[Service]\nExecStartPre=-/usr/bin/timeout 10 /bin/sh -c '[ -e /run/without ] || until [ -e /sys/class/net/tnew0 ]; do sleep 0.01; done'\n" > "$U/test.conf"
echo 'ACTION=="move", SUBSYSTEM=="net", KERNEL=="tnew0", PROGRAM="/bin/sleep 0.2"' > /etc/udev/rules.d/00-test.rules
systemctl daemon-reload; udevadm control --reload; ip link add told0 type dummy; udevadm settle
AT=60000 # microseconds from the word to start networkd until the card gets its name
once(){ systemctl stop systemd-networkd.socket systemd-networkd.service; ip link set tnew0 down; ip link set tnew0 name told0; udevadm settle
  systemctl start --no-block systemd-networkd.socket systemd-networkd.service; sleep "$(printf '0.%06d' "$AT")"; echo add > /sys/class/net/told0/uevent
  systemctl start systemd-networkd.service; udevadm settle; sleep 0.1; journalctl --sync
  journalctl -o short-monotonic --no-pager "_PID=$(systemctl show -P MainPID systemd-networkd)" | grep tnew0 > /run/said
  echo "$1 $AT $(networkctl list --no-legend --no-pager tnew0 | awk '{print $NF}') $(grep -c 'name change detected' /run/said) $(sed 's/^\[ *//; s/\]//' /run/said | awk '/name change/{a=$1} /Configuring with/&&a{d=int(($1-a)*1000)} END{if(d=="")d="-"; print d}') $(grep -o 'Failed to configure.*' /run/said | head -1)" >> /root/names.txt; }
for _ in $(seq "$1"); do
  touch /run/without; once without; rm /run/without; SAW=$(tail -1 /root/names.txt | cut -d' ' -f4); once with
  [ "$SAW" = 0 ] && AT=$((AT + RANDOM % 1500)) || AT=$((AT - RANDOM % 1500)); [ $AT -lt 0 ] && AT=0; [ $AT -gt 400000 ] && AT=400000; done
echo done >> /root/names.txt
INSIDE
old "systemd-run --quiet --unit=names /root/names.sh $3" || fail "starting it"
for _ in $(seq 220); do sleep 5; old 'cat /root/names.txt' > "$O/names.txt" 2> /dev/null && grep -q '^done' "$O/names.txt" && break; done
grep -q '^done' "$O/names.txt" || bad "it did not get through all rounds"
for how in without with; do say "== $how the remedy: $(grep -c "^$how " "$O/names.txt") starts, how the card ended up"; grep "^$how " "$O/names.txt" | cut -d' ' -f3,6- | sort | uniq -c | tee -a "$R"; done
say "      the name came $(grep '^without' "$O/names.txt" | cut -d' ' -f2 | sort -n | sed -n '1p;$p' | tr '\n' ' ')microseconds after the word to start, and networkd saw the old one $(grep '^without' "$O/names.txt" | cut -d' ' -f4 | grep -c 1) times, and went on within 50 ms $(grep '^without' "$O/names.txt" | cut -d' ' -f5 | awk '$1 != "-" && $1 < 50' | wc -l) times"
grep -q '^without [0-9]* failed' "$O/names.txt" || bad "it never went wrong without the remedy, so this shows nothing"
grep '^with ' "$O/names.txt" | grep -qv '^with [0-9]* configuring' && bad "it went wrong with the remedy"
end

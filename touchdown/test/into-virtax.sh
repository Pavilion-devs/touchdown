#!/usr/bin/env bash
# Copies a running server from the outside into real Virtax, and starts the copy there.   into-virtax.sh BIN_DIR OUT_DIR
# Needs a cluster (gate/install.sh) on this machine, the world of world.sh, KVM, qemu, mtools and dosfstools.
# The server boots by BIOS, runs Debian 12, and takes orders into PostgreSQL all the time.
. "$(dirname "$0")/common.sh"

old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 virtio-blk-pci user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22
# This test is about the copying, so the copies start as they are, without the fitter. For that the server has to take an address
# on whichever card it finds. In rehearse.sh nobody helps like this.
old 'touch /etc/cloud/cloud-init.disabled; rm -f /etc/netplan/*; printf "network:\n  version: 2\n  ethernets:\n    any:\n      match: {name: \"e*\"}\n      dhcp4: true\n" > /etc/netplan/any.yaml; chmod 600 /etc/netplan/any.yaml; netplan generate' || fail "network settings"
say "== the old server: Debian 12, Linux $(old uname -r), $(old '[ -d /sys/firmware/efi ] && echo UEFI || echo BIOS'), $(ping -c 5 -i .2 -q 203.0.113.2 | sed -nE 's|.*= [^/]*/([^/]*)/.*|\1|p') ms away"
orders

say "== touchdown approach"
mkfifo "$W/orders"; "$BIN/touchdown" approach root@203.0.113.2 --name shop --ssh "ssh $KEY -p 2222" --from 203.0.113.2/32 --parts "$BIN" --json < "$W/orders" > "$O/events.txt" 2> "$O/touchdown.err" & T=$!
exec 3> "$W/orders"
E=$(event ready 150) || fail "the receiver's machine"; say "      receiver running in Virtax $(printf %.1f "$(of "$E" seconds)") s after asking, at $(of "$E" receiver)"
E=$(event copied 300) || fail "first round"; say "      first round: $(($(of "$E" sent) >> 20)) MiB in $(printf %.1f "$(of "$E" seconds)") s; $(confirmed) orders confirmed so far"

NET=$(vx network create --name new --json | id) || fail "network"
fly(){ # name disk before: starts a copy in Virtax, and looks into it from the outside world
  local m p t got units; t=$(now)
  m=$(vx machine create "$2" --kind efi --name "$1" --cpus 2 --memory 1536M --net "eth0=$NET" --json | id) || fail "$1: Virtax refused the machine"
  ( vx machine wait "$m" running; script -qefc "timeout 150 vx machine console $m" "$O/console-$1.txt" < <(sleep 150) ) > /dev/null 2>&1 &
  p=$(vx port allocate ports tcp --to "$m:eth0:22" --from 203.0.113.2/32 --json) || fail "$1: no port"; PORT=$(of "$p" port)
  for _ in $(seq 90); do new true 2>/dev/null && break; sleep .5; done; new true || { tail -c 1500 "$O/console-$1.txt"; fail "$1: the copy does not answer"; }
  say "      $1: answers from the outside $(since "$t") s after asking for the machine; $(new 'uname -r; systemd-detect-virt; [ -d /sys/firmware/efi ] && echo UEFI' | tr '\n' ' ')"
  # First, as the database goes through its log when it starts, and answers nobody before that is done.
  units=$(new 'timeout 60 systemctl is-system-running --wait; systemctl --failed --no-legend --plain' 2>/dev/null | tr '\n' ' ')
  got=$(new "cd /; su postgres -c \"psql -qAt -c 'create extension amcheck' -c \\\"select bt_index_check('orders_pkey', true)\\\" -c 'select count(*) from orders where id <= $3'\"" 2> "$O/check.err" | tail -1)
  [ "$got" = "$3" ] || fail "$1: the copy has $got of $3 confirmed orders; $(cat "$O/check.err")"
  ok "$1: a second server in Virtax with all $3 confirmed orders, database sound, system $units"
  vx port release "$(of "$p" id)" > /dev/null; vx machine stop "$m" --force --wait > /dev/null; vx machine remove "$m" --disks all > /dev/null; }
sleep 1; before=$(confirmed); echo "cut first" >&3; E=$(event cut 120 1) || fail "cut"
say "      cut: writes held for $(ms "$E" frozen_ms) ms, $(of "$E" left) chunks left, try $(of "$E" tries), disk copied in $(ms "$E" copy_ms) ms"
moving || fail "the old server stands still after a cut"; fly first "$(of "$E" disk)" "$before"

say "== the way between them breaks for five seconds, and then the server is held"
sudo ip link set wan0 down; sleep 5; sudo ip link set wan0 up
# TCP waits longer each time before it sends again, so the orders may take some seconds more to go on.
moving || moving || moving || moving || fail "orders do not go on after the break"; sleep 3
before=$(confirmed); printf 'hold last\nthaw\n' >&3; E=$(event held 120) || fail "holding"
grep -q '"event":"ignored","order":"thaw"' "$O/events.txt" && ok "a thaw that comes before the disk is copied is not listened to" || fail "an early thaw was not ignored"
sum=$(sha256sum < "$W/old.raw" | cut -d' ' -f1); at=$(confirmed); sleep .3; [ "$(confirmed)" = "$at" ] || fail "orders came in while it was held"
echo thaw >&3; T2=$(event thawed 10) || fail "thaw"; [ "$(of "$T2" held)" = true ] || fail "the old server was let go too early"
say "      hold: writes held for $(ms "$E" frozen_ms) ms until all was there and checked, disk copied in $(ms "$E" copy_ms) ms more"
IMG=$(vx disk from-image docker.io/library/busybox:1.37 --name judge --json | id); vx disk wait "$IMG" > /dev/null
J=$(vx machine create "$IMG" --name judge --cpus 2 --memory 512M --block "last=$(of "$E" disk)" --json -- sleep 600 | id) || fail "judge"; vx machine wait "$J" running
there=$(vx machine exec "$J" -- sh -c 'for d in /sys/block/*; do [ "$(cat $d/serial 2>/dev/null)" = last ] && sha256sum < /dev/${d##*/}; done' | cut -d' ' -f1)
vx machine stop "$J" --force --wait > /dev/null; vx machine remove "$J" > /dev/null
[ "$there" = "$sum" ] && ok "last: another machine in Virtax reads all 5 GiB of it, and they are the old server's: ${sum:0:32}" || fail "last differs: $there, and $sum on the old server"
moving || fail "the old server did not go on after it was held"; fly last "$(of "$E" disk)" "$before"

echo stop >&3; wait $T || fail "touchdown did not end well"
[ "$(left shop)" = 0 ] && ok "after the move nothing of it is left on Virtax" || fail "$(left shop) things of the move are left"

say "== touchdown is killed in the middle of a copy"
mv "$O/events.txt" "$O/events-shop.txt"; exec 3>&-; sleep 1000 > "$W/orders" & sleep .2
"$BIN/touchdown" approach root@203.0.113.2 --name wreck --ssh "ssh $KEY -p 2222" --from 203.0.113.2/32 --parts "$BIN" --json < "$W/orders" > "$O/events.txt" 2> "$O/touchdown.err" & T=$!
event progress 120 5 > /dev/null || fail "the second move"; kill -9 $T; sleep 3
[ -z "$(old 'pgrep -f [/]proc/self/fd/9; ls /dev/shm /run | grep touchdown')" ] && moving && ok "on the old server nothing is left of it, and orders go on" || fail "the agent is still on the old server"
n=$(left wreck); [ "$n" -ge 5 ] || fail "only $n things to clean up, so this shows nothing"
"$BIN/touchdown" abort wreck && [ "$(left wreck)" = 0 ] && ok "touchdown abort finds and removes the $n things it left on Virtax" || fail "abort left $(left wreck) things"
say "PASSED"

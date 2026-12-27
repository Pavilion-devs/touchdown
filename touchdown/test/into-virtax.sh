#!/usr/bin/env bash
# Copies a running server from the outside into real Virtax, and starts the copy there.   into-virtax.sh BIN_DIR OUT_DIR
# Needs a cluster (gate/install.sh) on this machine, the world of world.sh, KVM, qemu, mtools and dosfstools.
# The server boots by BIOS, runs Debian 12, and takes orders into PostgreSQL all the time.
set -uo pipefail
. "$HOME/virtax-one/env"
BIN=$(realpath "$1"); mkdir -p "$2"; O=$(realpath "$2"); W=$(mktemp -d /var/tmp/td.XXXX); R=$O/results.txt; : > "$R"
URL=https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2
say(){ echo "$*" | tee -a "$R"; }; ok(){ say "ok    $*"; }
fail(){ say "FAILED: $*"; tail -8 "$O/events.txt" "$O/touchdown.err" "$O/orders.err" 2>/dev/null | cut -c1-300; vx machine list; vx disk list; vx port list; exit 1; }
trap 'exec 3>&-; sleep 1; pkill -f "vx machine console"; kill $(jobs -p) 2>/dev/null; sudo pkill -F "$W/old.pid" 2>/dev/null; sudo rm -rf "$W"' EXIT
KEY="-i $W/key -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=5 -o ServerAliveInterval=15"
old(){ ssh $KEY -p 2222 root@203.0.113.2 "$@"; }
new(){ sudo ip netns exec world ssh $KEY -p "$PORT" root@203.0.113.1 "$@"; }
now(){ date +%s.%N; }; since(){ echo "$(now) - $1" | bc | xargs printf '%.1f'; }; id(){ jq -er .id; }
event(){ # name seconds [count]: the last such event, once there are that many
  for _ in $(seq $(($2 * 10))); do [ "$(grep -c "\"event\":\"$1\"" "$O/events.txt")" -ge "${3:-1}" ] && { grep "\"event\":\"$1\"" "$O/events.txt" | tail -1; return; }
  grep -q '"event":"failed"' "$O/events.txt" && return 1; sleep .1; done; return 1; }
of(){ jq -r ".$2" <<< "$1"; }; ms(){ printf %.0f "$(of "$1" "$2")"; }
confirmed(){ grep -E '^[0-9]+$' "$O/orders.txt" | tail -1; }
moving(){ local a; a=$(confirmed); for _ in $(seq 60); do sleep .05; [ "$(confirmed)" != "$a" ] && return 0; done; return 1; }

# The old server.
ssh-keygen -q -t ed25519 -N '' -f "$W/key"; curl -fsSL --retry 3 -o "$W/image" "$URL" || fail "no image"
qemu-img convert -O raw "$W/image" "$W/old.raw"; rm "$W/image"; truncate -s 5G "$W/old.raw"
printf 'instance-id: old\nlocal-hostname: old-server\n' > "$W/meta-data"
printf '#cloud-config\ndisable_root: false\nusers:\n  - name: root\n    ssh_authorized_keys: ["%s"]\n' "$(cat "$W/key.pub")" > "$W/user-data"
mkfs.vfat -n CIDATA -C "$W/seed.img" 1024 > /dev/null; mcopy -i "$W/seed.img" "$W/meta-data" "$W/user-data" ::
sudo ip netns exec world qemu-system-x86_64 -enable-kvm -cpu host -smp 2 -m 1024 -display none -serial "file:$O/serial-old.txt" -daemonize -pidfile "$W/old.pid" \
  -drive if=none,id=d,file="$W/old.raw",format=raw,cache=none,discard=unmap -device virtio-blk-pci,drive=d,bootindex=1 \
  -drive if=virtio,file="$W/seed.img",format=raw,readonly=on -nic user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22 || fail "qemu"
for _ in $(seq 90); do old true 2>/dev/null && break; sleep 1; done
old 'cloud-init status --wait > /dev/null; export DEBIAN_FRONTEND=noninteractive; apt-get update -qq && apt-get install -y -qq postgresql > /dev/null 2>&1; cd /; su postgres -c "psql -qc \"create table orders (id bigserial primary key, note text)\""' || fail "installing PostgreSQL"
# Its network settings name the card it has now. Changing that is for the fitter, which is still to come: until then the old
# server takes an address on whichever card it finds at its next start.
old 'touch /etc/cloud/cloud-init.disabled; rm -f /etc/netplan/*; printf "network:\n  version: 2\n  ethernets:\n    any:\n      match: {name: \"e*\"}\n      dhcp4: true\n" > /etc/netplan/any.yaml; chmod 600 /etc/netplan/any.yaml; netplan generate' || fail "network settings"
say "== the old server: Debian 12, Linux $(old uname -r), $(old '[ -d /sys/firmware/efi ] && echo UEFI || echo BIOS'), $(ping -c 5 -i .2 -q 203.0.113.2 | sed -nE 's|.*= [^/]*/([^/]*)/.*|\1|p') ms away"
ssh $KEY -p 2222 root@203.0.113.2 'cd /; while :; do echo "insert into orders (note) values (md5(random()::text)) returning id;"; done | su postgres -c "psql -qAt"' > "$O/orders.txt" 2> "$O/orders.err" &
sleep 2; moving || fail "no orders come in"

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
  got=$(new "cd /; su postgres -c \"psql -qAt -c 'create extension amcheck' -c \\\"select bt_index_check('orders_pkey', true)\\\" -c 'select count(*) from orders where id <= $3'\"" 2> "$O/check.err" | tail -1)
  units=$(new 'timeout 60 systemctl is-system-running --wait; systemctl --failed --no-legend --plain' 2>/dev/null | tr '\n' ' ')
  [ "$got" = "$3" ] || fail "$1: the copy has $got of $3 confirmed orders; $(cat "$O/check.err")"
  ok "$1: a second server in Virtax with all $3 confirmed orders, database sound, system $units"
  vx port release "$(of "$p" id)" > /dev/null; vx machine stop "$m" --force --wait > /dev/null; vx machine remove "$m" --disks all > /dev/null; }
sleep 1; before=$(confirmed); echo "cut first" >&3; E=$(event cut 120 1) || fail "cut"
say "      cut: writes held for $(ms "$E" frozen_ms) ms, $(of "$E" left) chunks left, try $(of "$E" tries), disk copied in $(ms "$E" copy_ms) ms"
moving || fail "the old server stands still after a cut"; fly first "$(of "$E" disk)" "$before"

say "== the way between them breaks for five seconds, and then the landing"
sudo ip link set wan0 down; sleep 5; sudo ip link set wan0 up; moving || fail "orders do not go on after the break"; sleep 3
before=$(confirmed); printf 'land last\nthaw\n' >&3; E=$(event landed 120) || fail "landing"
grep -q '"event":"ignored","order":"thaw"' "$O/events.txt" && ok "a thaw that comes before the disk is copied is not listened to" || fail "an early thaw was not ignored"
sum=$(sha256sum < "$W/old.raw" | cut -d' ' -f1); at=$(confirmed); sleep .3; [ "$(confirmed)" = "$at" ] || fail "orders came in during the landing"
echo thaw >&3; T2=$(event thawed 10) || fail "thaw"; [ "$(of "$T2" held)" = true ] || fail "the old server was let go too early"
say "      landing: writes held for $(ms "$E" frozen_ms) ms until all was there and checked, disk copied in $(ms "$E" copy_ms) ms more"
IMG=$(vx disk from-image docker.io/library/busybox:1.37 --name judge --json | id); vx disk wait "$IMG" > /dev/null
J=$(vx machine create "$IMG" --name judge --cpus 2 --memory 512M --block "last=$(of "$E" disk)" --json -- sleep 600 | id) || fail "judge"; vx machine wait "$J" running
there=$(vx machine exec "$J" -- sh -c 'for d in /sys/block/*; do [ "$(cat $d/serial 2>/dev/null)" = last ] && sha256sum < /dev/${d##*/}; done' | cut -d' ' -f1)
vx machine stop "$J" --force --wait > /dev/null; vx machine remove "$J" > /dev/null
[ "$there" = "$sum" ] && ok "last: another machine in Virtax reads all 5 GiB of it, and they are the old server's: ${sum:0:32}" || fail "last differs: $there, and $sum on the old server"
moving || fail "the old server did not go on after the landing"; fly last "$(of "$E" disk)" "$before"

echo stop >&3; wait $T || fail "touchdown did not end well"
left(){ for what in machine port network disk; do vx $what list --label "touchdown=$1" --json | jq '.. | .id? // empty'; done | wc -l; }
[ "$(left shop)" = 0 ] && ok "after the move nothing of it is left on Virtax" || fail "$(left shop) things of the move are left"

say "== touchdown is killed in the middle of a copy"
mv "$O/events.txt" "$O/events-shop.txt"; exec 3>&-; sleep 1000 > "$W/orders" & sleep .2
"$BIN/touchdown" approach root@203.0.113.2 --name wreck --ssh "ssh $KEY -p 2222" --from 203.0.113.2/32 --parts "$BIN" --json < "$W/orders" > "$O/events.txt" 2> "$O/touchdown.err" & T=$!
event progress 120 5 > /dev/null || fail "the second move"; kill -9 $T; sleep 3
[ -z "$(old 'pgrep -f [/]proc/self/fd/9; ls /dev/shm | grep touchdown')" ] && moving && ok "on the old server nothing is left of it, and orders go on" || fail "the agent is still on the old server"
n=$(left wreck); [ "$n" -ge 5 ] || fail "only $n things to clean up, so this shows nothing"
"$BIN/touchdown" abort wreck && [ "$(left wreck)" = 0 ] && ok "touchdown abort finds and removes the $n things it left on Virtax" || fail "abort left $(left wreck) things"
say "PASSED"

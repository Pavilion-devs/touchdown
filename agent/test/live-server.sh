#!/usr/bin/env bash
# Copies the boot disk of a running server that takes orders into PostgreSQL, from inside that server, and starts the
# copy as a second one.   live-server.sh BIN_DIR OUT_DIR debian-12|ubuntu-22.04|ubuntu-24.04 [way-on [road] | early]
# With `way-on` or `early` only that part of it.
# Needs KVM, qemu, mtools, dosfstools and 20 GB. The server is a virtual machine made from the distribution's image.
set -uo pipefail
BIN=$(realpath "$1"); mkdir -p "$2"; O=$(realpath "$2"); WHICH=$3; ONLY=${4:-}; W=$(mktemp -d /var/tmp/td.XXXX); R=$O/results.txt; : > "$R"
case $WHICH in # each with another kind of disk, as each has its own driver
  debian-12) URL=https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2; DISK="virtio-blk-pci,drive=d,bootindex=1";;
  ubuntu-22.04) URL=https://cloud-images.ubuntu.com/jammy/current/jammy-server-cloudimg-amd64.img; DISK="virtio-scsi-pci -device scsi-hd,drive=d,bootindex=1";;
  ubuntu-24.04) URL=https://cloud-images.ubuntu.com/noble/current/noble-server-cloudimg-amd64.img; DISK="nvme,drive=d,serial=old,bootindex=1";;
esac
say(){ echo "$*" | tee -a "$R"; }; ok(){ say "ok    $*"; }
fail(){ say "FAILED: $*"; tail -n 5 "$O/events.txt" "$O/agent.err" "$O/receiver.txt" "$O/orders.err" 2>/dev/null; grep why "$O/events.txt" | tail -n 2; tail -n 15 "$O"/serial-*.txt | cut -c1-200; exit 1; }
clean(){ exec 3>&-; kill $(jobs -p) $(cat "$W"/*.pid 2>/dev/null) 2>/dev/null; rm -rf "$W"; }; trap clean EXIT
SSH="ssh -i $W/key -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=3 -o ServerAliveInterval=15"
server(){ # name disk port: starts one
  qemu-system-x86_64 -enable-kvm -cpu host -smp 2 -m 1536 -display none -serial "file:$O/serial-$1.txt" -daemonize -pidfile "$W/$1.pid" \
    -drive if=none,id=d,file="$2",format=raw,cache=none,discard=unmap -device $DISK \
    -drive if=virtio,file="$W/seed.img",format=raw,readonly=on -nic "user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:$3-:22,hostfwd=tcp:127.0.0.1:$(($3 + 1000))-:8000" ${NIC2:-}
  local until=$((SECONDS + 150)); while [ $SECONDS -lt $until ]; do $SSH -p "$3" root@127.0.0.1 true 2>/dev/null && return 0; sleep 1; done; return 1; }
old(){ $SSH -p 2222 root@127.0.0.1 "$@"; }; new(){ $SSH -p 2223 root@127.0.0.1 "$@"; }
event(){ for _ in $(seq $(($2 * 20))); do [ "$(grep -c "\"event\":\"$1\"" "$O/events.txt")" -ge "${3:-1}" ] && { grep "\"event\":\"$1\"" "$O/events.txt" | tail -1; return; }
  grep -q '"event":"failed"' "$O/events.txt" && return 1; sleep .05; done; return 1; }
of(){ python3 -c 'import json,sys; print(json.loads(sys.argv[1])[sys.argv[2]])' "$1" "$2"; }
confirmed(){ grep -E '^[0-9]+$' "$O/orders.txt" | tail -1; }
moving(){ local a; a=$(confirmed); for _ in $(seq 60); do sleep .05; [ "$(confirmed)" != "$a" ] && return 0; done; return 1; }

ssh-keygen -q -t ed25519 -N '' -f "$W/key"; curl -fsSL --retry 3 -o "$W/image" "$URL" || fail "no image"
qemu-img convert -O raw "$W/image" "$W/old.raw"; rm "$W/image"; truncate -s 5G "$W/old.raw"; truncate -s 5G "$W/copy.raw"
printf 'instance-id: old\nlocal-hostname: old-server\n' > "$W/meta-data"
printf '#cloud-config\ndisable_root: false\nusers:\n  - name: root\n    ssh_authorized_keys: ["%s"]\n' "$(cat "$W/key.pub")" > "$W/user-data"
mkfs.vfat -n CIDATA -C "$W/seed.img" 1024 > /dev/null; mcopy -i "$W/seed.img" "$W/meta-data" "$W/user-data" ::
server old "$W/old.raw" 2222 || fail "the old server did not start"
old 'cloud-init status --wait > /dev/null; export DEBIAN_FRONTEND=noninteractive; apt-get update -qq && apt-get install -y -qq postgresql > /dev/null 2>&1; cd /; su postgres -c "psql -qc \"create table orders (id bigserial primary key, note text)\""' || fail "installing PostgreSQL"
say "== $WHICH, Linux $(old uname -r), root on $(old 'findmnt -no SOURCE,FSTYPE / | tr -s " "')"
$SSH -p 2222 root@127.0.0.1 'cd /; while :; do echo "insert into orders (note) values (md5(random()::text)) returning id;"; done | su postgres -c "psql -qAt"' > "$O/orders.txt" 2> "$O/orders.err" &
scp -q -P 2222 ${SSH#ssh} "$BIN/touchdown-agent" root@127.0.0.1:/root/ || fail "sending the agent"
moving || fail "no orders come in"
agent(){ # words: starts a receiver and an agent, and waits for the first round
  exec 3>&-; [ -n "$AGENT" ] && { kill $RECEIVER $AGENT; wait $RECEIVER $AGENT; } 2>/dev/null; rm -f "$W/orders"; mkfifo "$W/orders"; : > "$O/events.txt"
  KEY=$(od -An -N32 -tx1 /dev/urandom | tr -d " \n"); "$BIN/touchdown-receiver" 127.0.0.1:9000 <<< $KEY 2> "$O/receiver.txt" & RECEIVER=$!; sleep 1
  $SSH -p 2222 root@127.0.0.1 "/root/touchdown-agent copy / --to 10.0.2.2:9000 --disk $W/copy.raw $*" < "$W/orders" > "$O/events.txt" 2> "$O/agent.err" & AGENT=$!; exec 3> "$W/orders"; echo $KEY >&3
  event tracking 20 > /dev/null || fail "tracking"; C=$(event copied 200) || fail "first round"; }
RECEIVER=; AGENT=; NIC2=
if [ -z "$ONLY" ]; then
agent --audit 300; F=$(event found 1); say "      disk $(of "$F" disk), $(($(of "$F" size) >> 20)) MiB"
say "      first round: $(($(of "$C" sent) >> 20)) MiB in $(of "$C" seconds) s; $(confirmed) orders confirmed so far"
for i in 1 2; do
  # Many small files, every other one deleted, on a disk that is slow to take discards: the kernel then joins discards of
  # places far apart into one request.
  [ $i = 2 ] && say "      $(old 'D=$(lsblk -no PKNAME "$(findmnt -no SOURCE /)"); Q=/sys/block/$D/queue; echo mq-deadline > $Q/scheduler; echo 4 > $Q/nr_requests; mount -o remount,discard /
    mkdir /many; for n in $(seq 6000); do head -c 16384 /dev/urandom > /many/$n; done; sync; rm /many/*[02468]; sync; sleep 2; rm -r /many; sync; fstrim /; sleep 1; sync
    set -- $(cat /sys/block/$D/stat); echo "discards: ${12} requests, ${13} more merged into them, $((${14} / 2048)) MiB"' 2>&1 | tail -1)"
  sleep 1; before=$(confirmed); echo cut >&3; C=$(event cut 60 $i) || fail "cut $i"; cp --sparse=always "$W/copy.raw" "$W/new.raw"; echo go >&3
  server new "$W/new.raw" 2223 || fail "the copy did not start"
  # It lost its power, as far as the database knows, and first goes through what it had written down.
  got=$(new "cd /; for n in \$(seq 120); do su postgres -c 'pg_isready -q' && break; sleep .5; done; su postgres -c \"psql -qAt -c 'create extension amcheck' -c \\\"select bt_index_check('orders_pkey', true)\\\" -c 'select count(*) from orders where id <= $before'\"" 2> "$O/check.err" | tail -1)
  units=$(new 'systemctl is-system-running --wait; systemctl --failed --no-legend --plain' 2>/dev/null | tr '\n' ' ')
  [ "$got" = "$before" ] || fail "the copy has $got of $before confirmed orders; $(cat "$O/check.err")"
  ok "cut $i: the copy starts, has all $before confirmed orders, database sound, system $units"; say "      writes held for $(printf %.0f "$(of "$C" frozen_ms)") ms, $(of "$C" left) chunks left, try $(of "$C" tries)"
  kill "$(cat "$W/new.pid")"; sleep 1; rm -f "$W/new.pid" "$W/new.raw"; done
N=$(grep -c '"event":"audited"' "$O/events.txt"); A=$(event audited 200 $((N + 2))) && ok "audit: the whole disk read again in $(of "$A" seconds) s, no write went unseen" || fail "audit"
echo land >&3; C=$(event landed 60) || fail "landing"; sleep .3; moving && fail "orders came in during the landing"
cmp "$W/old.raw" "$W/copy.raw" && ok "landing: orders held for $(printf %.0f "$(of "$C" frozen_ms)") ms so far, and the whole disk is the same: $(sha256sum < "$W/copy.raw" | cut -c1-32)" || fail "landing: the copy differs"
echo thaw >&3; C=$(event thawed 10) || fail "thaw"; [ "$(of "$C" held)" = True ] && moving && ok "called off: the old server takes orders again, $(confirmed) so far" || fail "the old server did not go on"
fi
. "$(dirname "$0")/fence.sh"
[ "$ONLY" = early ] || . "$(dirname "$0")/way-on.sh"
say "PASSED"

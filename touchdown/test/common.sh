# What the tests with an old server outside and Virtax inside share. They call it with BIN_DIR OUT_DIR as their own words.
# It needs a cluster (gate/install.sh) on this machine, the world of world.sh, KVM, qemu, mtools and dosfstools.
set -uo pipefail
. "$HOME/virtax-one/env"
BIN=$(realpath "$1"); mkdir -p "$2"; O=$(realpath "$2"); W=$(mktemp -d /var/tmp/td.XXXX); R=$O/results.txt; : > "$R"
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


old_server(){ # url, how qemu calls its disk, and its network: starts an old server in the world, with PostgreSQL
  ssh-keygen -q -t ed25519 -N '' -f "$W/key"; curl -fsSL --retry 3 -o "$W/image" "$1" || fail "no image"
  qemu-img convert -O raw "$W/image" "$W/old.raw"; rm "$W/image"; truncate -s 5G "$W/old.raw"
  printf 'instance-id: old\nlocal-hostname: old-server\n' > "$W/meta-data"
  printf '#cloud-config\ndisable_root: false\nusers:\n  - name: root\n    ssh_authorized_keys: ["%s"]\n' "$(cat "$W/key.pub")" > "$W/user-data"
  mkfs.vfat -n CIDATA -C "$W/seed.img" 1024 > /dev/null; mcopy -i "$W/seed.img" "$W/meta-data" "$W/user-data" ::
  sudo ip netns exec world qemu-system-x86_64 -enable-kvm -cpu host -smp 2 -m 1024 -display none -serial "file:$O/serial-old.txt" -daemonize -pidfile "$W/old.pid" \
    -drive if=none,id=d,file="$W/old.raw",format=raw,cache=none,discard=unmap -device "$2,drive=d,bootindex=1" \
    -drive if=virtio,file="$W/seed.img",format=raw,readonly=on -nic "$3" || fail "qemu"
  for _ in $(seq 90); do old true 2>/dev/null && break; sleep 1; done
  old 'cloud-init status --wait > /dev/null; export DEBIAN_FRONTEND=noninteractive; apt-get update -qq && apt-get install -y -qq postgresql > /dev/null 2>&1; cd /; su postgres -c "psql -qc \"create table orders (id bigserial primary key, note text)\""' || fail "installing PostgreSQL"; }
orders(){ # orders come in from now on, and never wait
  ssh $KEY -p 2222 root@203.0.113.2 'cd /; while :; do echo "insert into orders (note) values (md5(random()::text)) returning id;"; done | su postgres -c "psql -qAt"' > "$O/orders.txt" 2> "$O/orders.err" &
  sleep 2; moving || fail "no orders come in"; }
left(){ for what in machine port network disk; do vx $what list --label "touchdown=$1" --json | jq '.. | .id? // empty'; done | wc -l; }

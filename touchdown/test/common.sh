# What the tests with an old server outside and Virtax inside share. They call it with BIN_DIR OUT_DIR as their own words.
# It needs a cluster (gate/install.sh) on this machine, the world of world.sh, KVM, qemu, mtools and dosfstools.
set -uo pipefail
. "$HOME/virtax-one/env"
BIN=$(realpath "$1"); mkdir -p "$2"; O=$(realpath "$2"); W=$(mktemp -d /var/tmp/td.XXXX); R=$O/results.txt; : > "$R"
say(){ echo "$*" | tee -a "$R"; }; ok(){ say "ok    $*"; }
fail(){ say "FAILED: $*"; tail -8 "$O/events.txt" "$O/touchdown.err" "$O/orders.err" 2>/dev/null | cut -c1-300; vx machine list; vx disk list; vx port list; exit 1; }
BAD=; bad(){ say "FAILED: $*"; BAD=1; } # as fail, but what comes next can still be tried
end(){ [ -z "$BAD" ] || fail "not all of it went well"; say "PASSED"; }
trap 'exec 3>&-; sleep 1; pkill -f "vx machine console"; sudo pkill -f test/client.py; kill $(jobs -p) 2>/dev/null; sudo pkill -F "$W/old.pid" 2>/dev/null; sudo rm -rf "$W"; sweep' EXIT
sweep(){ for m in $(vx machine list --json | jq -r ".. | .id? // empty"); do vx machine stop "$m" --force --wait; vx machine remove "$m" --disks all; done > /dev/null 2>&1; } # a server that landed stays, and the next test wants its name
KEY="-i $W/key -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=5 -o ServerAliveInterval=15"
OLD_AT=203.0.113.2 OLD_PORT=2222 FROM=203.0.113.2 FOLK=world # where the old server is and calls from, and where the clients live
old(){ ssh $KEY -p $OLD_PORT "root@$OLD_AT" "$@"; }
new(){ sudo ip netns exec world ssh $KEY -p "$PORT" root@203.0.113.1 "$@"; }
now(){ date +%s.%N; }; since(){ echo "$(now) - $1" | bc | xargs printf '%.1f'; }; id(){ jq -er .id; }
event(){ # name seconds [count]: the last such event, once there are that many
  for _ in $(seq $(($2 * 10))); do [ "$(grep -c "\"event\":\"$1\"" "$O/events.txt")" -ge "${3:-1}" ] && { grep "\"event\":\"$1\"" "$O/events.txt" | tail -1; return; }
  grep -q '"event":"failed"' "$O/events.txt" && return 1; sleep .1; done; return 1; }
of(){ jq -r ".$2" <<< "$1"; }; ms(){ printf %.0f "$(of "$1" "$2")"; }
confirmed(){ grep -E '^[0-9]+$' "$O/orders.txt" | tail -1; }
moving(){ local a; a=$(confirmed); for _ in $(seq 60); do sleep .05; [ "$(confirmed)" != "$a" ] && return 0; done; return 1; }


in_world(){ sudo ip netns exec world "$@"; }; street(){ sudo ip netns exec street "$@"; }
own_address(){ # system: gives the old server a fixed address on a network of its own, and visitors one on another. Sets what old_server needs
  case $1 in
    debian-12) URL=https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2;;
    debian-13) URL=https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2;;
    ubuntu-22.04) URL=https://cloud-images.ubuntu.com/jammy/current/jammy-server-cloudimg-amd64.img;;
    ubuntu-24.04) URL=https://cloud-images.ubuntu.com/noble/current/noble-server-cloudimg-amd64.img;;
    ubuntu-26.04) URL=https://cloud-images.ubuntu.com/releases/26.04/release/ubuntu-26.04-server-cloudimg-amd64.img;;
    ubuntu-24.04-lvm) URL=file://$HOME/installed.img OLD_DISK=16G; [ -s "$HOME/installed.img" ] || "$(dirname "$0")/installed.sh" "$HOME/installed.img" || fail "the installer";;
  esac
  OLD_AT=198.51.100.10 OLD_PORT=22 FROM=198.51.100.10 FOLK=street VISITOR=192.0.2.7 PATIENCE=30
  in_world ip tuntap add lan0 mode tap; in_world ip addr add 198.51.100.1/24 dev lan0; in_world ip link set lan0 up
  sudo ip netns add street; street ip link set lo up; sudo ip link add st0 netns world type veth peer name eth0 netns street
  in_world ip addr add 192.0.2.1/24 dev st0; in_world ip link set st0 up; street ip addr add $VISITOR/24 dev eth0; street ip link set eth0 up; street ip route add default via 192.0.2.1
  in_world sysctl -qw net.ipv4.ip_forward=1; in_world iptables -t nat -A POSTROUTING -o up1 -j MASQUERADE; sudo ip route add 198.51.100.0/24 via 203.0.113.2
  NETWORK='{"version": 2, "ethernets": {"main": {"match": {"macaddress": "52:54:00:aa:bb:cc"}, "addresses": ["198.51.100.10/24"], "gateway4": "198.51.100.1", "nameservers": {"addresses": ["1.1.1.1"]}}}}'
  CARD="tap,ifname=lan0,script=no,downscript=no,model=virtio-net-pci,mac=52:54:00:aa:bb:cc"; }
old_server(){ # url, how qemu calls its disk, and its network: starts an old server in the world, with PostgreSQL
  ssh-keygen -q -t ed25519 -N '' -f "$W/key"; curl -fsSL --retry 3 -o "$W/image" "$1" || fail "no image"
  qemu-img convert -O raw "$W/image" "$W/old.raw"; rm "$W/image"; truncate -s "${OLD_DISK:-5G}" "$W/old.raw"
  printf 'instance-id: old\nlocal-hostname: old-server\n' > "$W/meta-data"
  printf '#cloud-config\ndisable_root: false\nusers:\n  - name: root\n    ssh_authorized_keys: ["%s"]\n' "$(cat "$W/key.pub")" > "$W/user-data"
  mkfs.vfat -n CIDATA -C "$W/seed.img" 1024 > /dev/null; mcopy -i "$W/seed.img" "$W/meta-data" "$W/user-data" ::; [ -z "${NETWORK:-}" ] || mcopy -i "$W/seed.img" - ::network-config <<< "$NETWORK"
  start_old "$2" "$3"
  old 'cloud-init status --wait > /dev/null; swapoff -a; export DEBIAN_FRONTEND=noninteractive; apt-get update -qq && apt-get install -y -qq postgresql > /dev/null 2>&1; cd /; su postgres -c "psql -qc \"create table orders (id bigserial primary key, note text)\""' || fail "installing PostgreSQL"; }
start_old(){ # how qemu calls its disk, and its network
  sudo ip netns exec world qemu-system-x86_64 -enable-kvm -cpu host -smp 2 -m "${OLD_MEMORY:-1024}" -display none -serial "file:$O/serial-old.txt" -daemonize -pidfile "$W/old.pid" \
    -drive if=none,id=d,file="$W/old.raw",format=raw,cache=none,discard=unmap -device "$1,drive=d,bootindex=1" \
    -drive if=virtio,file="$W/seed.img",format=raw,readonly=on -nic "$2" || fail "qemu"
  for _ in $(seq 90); do old true 2>/dev/null && return; sleep 1; done; fail "the old server does not start"; }
shop(){ # a service on port 80 of the old server that takes orders from others, each written down before it is confirmed
  old 'cat > /usr/local/bin/orders.py; apt-get install -y -qq python3-psycopg2 > /dev/null 2>&1; printf "[Unit]\nAfter=postgresql.service\n[Service]\nUser=postgres\nAmbientCapabilities=CAP_NET_BIND_SERVICE\nExecStart=/usr/bin/python3 /usr/local/bin/orders.py\nRestart=always\n[Install]\nWantedBy=multi-user.target\n" > /etc/systemd/system/orders.service; systemctl daemon-reload; systemctl enable -q --now orders.service' < "$(dirname "$0")/orders.py" || fail "the order service"; }
docker_shop(){ # the same in two containers, one for the orders and one for the database, which has a volume of its own
  # With Docker the kernel remembers each connection for two minutes. At 70 orders a second, with three or four connections for each,
  # the 8,192 for which a server with 1 GB has room are gone after 40 s, and then it drops what comes. So this one gets more, for good.
  old 'cat > /root/orders.py; export DEBIAN_FRONTEND=noninteractive; systemctl disable -q --now postgresql; apt-get install -y -qq docker.io > /dev/null 2>&1; set -e; mkdir -p /root/shop
    echo nf_conntrack > /etc/modules-load.d/many.conf; echo net.netfilter.nf_conntrack_max=131072 > /etc/sysctl.d/90-many.conf; modprobe nf_conntrack; sysctl -qp /etc/sysctl.d/90-many.conf; mv /root/orders.py /root/shop/
    sed -i "s/\"dbname=postgres\"/\"host=db dbname=postgres user=postgres password=shop\"/" /root/shop/orders.py
    printf "FROM python:3.13-alpine\nRUN pip install -q psycopg2-binary\nCOPY orders.py /\nCMD [\"python3\", \"/orders.py\"]\n" > /root/shop/Dockerfile
    docker network create shop; docker run -d --name db --network shop --restart always -e POSTGRES_PASSWORD=shop -v orders:/var/lib/postgresql/data postgres:17-alpine
    docker build -q -t shop /root/shop; until docker exec db pg_isready -q -h 127.0.0.1 -U postgres; do sleep .5; done; docker exec db psql -U postgres -qc "create table orders (id bigserial primary key, note text)"
    docker run -d --name shop --network shop --restart always -p 80:80 shop; sync' < "$(dirname "$0")/orders.py" > "$O/docker.txt" 2>&1 || fail "the containers: $(tail -3 "$O/docker.txt")"
  ASK='docker exec db psql -U postgres -qAtc "select id from orders"'; }
clients(){ # eight of them order from the outside without a pause. When the old server is silent they try the new one, once they know where it is
  # The service was only just told to start.
  for _ in $(seq 100); do sudo ip netns exec $FOLK bash -c "exec 3<> /dev/tcp/$OLD_AT/80" 2> /dev/null && break; sleep .1; done
  : > "$O/clients.txt"; rm -f "$W/new-url"; for _ in $(seq 8); do sudo ip netns exec $FOLK python3 "$(dirname "$0")/client.py" "http://$OLD_AT/" "$W/new-url" ${PATIENCE:-} >> "$O/clients.txt" 2>> "$O/clients.err" & done
  for _ in $(seq 50); do sleep .2; [ "$(served)" -gt 20 ] && return; done; fail "no orders come in from the outside"; }
served(){ grep -vc "^#" "$O/clients.txt"; }
flows(){ local a; a=$(served); for _ in $(seq "${1:-60}"); do sleep .05; [ "$(served)" -gt $((a + 8)) ] && return 0; done; return 1; }
orders(){ # orders come in from now on, and never wait
  ssh $KEY -p $OLD_PORT "root@$OLD_AT" 'cd /; while :; do echo "insert into orders (note) values (md5(random()::text)) returning id;"; done | su postgres -c "psql -qAt"' > "$O/orders.txt" 2> "$O/orders.err" &
  sleep 2; moving || fail "no orders come in"; }
approach(){ # name, more words: starts a move, with its orders on file 3, and waits for the first round
  exec 3>&-; rm -f "$W/orders"; mkfifo "$W/orders"; [ -s "$O/events.txt" ] && mv "$O/events.txt" "$O/events-$(date +%s).txt"; : > "$O/events.txt"
  "$BIN/touchdown" approach "root@$OLD_AT" --name "$1" --ssh "${LINE:-ssh} $KEY -p $OLD_PORT" --from "$FROM/32" --parts "$BIN" --json "${@:2}" < "$W/orders" > "$O/events.txt" 2> "$O/touchdown.err" & T=$!
  exec 3> "$W/orders"; E=$(event ready 150) || fail "$1: the receiver's machine"; at(){ of "$(jq -c ".open[]? | select(.port == $1)" <<< "$READY")" at; }; READY=$E
  E=$(event copied "${FIRST:-400}") || fail "$1: first round"; say "      $1: first round: $(($(of "$E" sent) >> 20)) MiB in $(printf %.1f "$(of "$E" seconds)") s"; }
traces(){ old 'ls -d /sys/fs/bpf/touchdown /etc/touchdown-fence /etc/systemd/system/touchdown-fence.service /etc/systemd/system/sysinit.target.wants/touchdown-fence.service /sys/class/net/touchdown /etc/systemd/system/*touchdown-way-on.service /etc/systemd/system/*/touchdown-way-on.service 2>/dev/null; ls /dev/shm | grep touchdown; true'; }
judge(){ # what the clients were told, held against what the new server has
  new "${ASK:-cd /; su postgres -c \"psql -qAtc 'select id from orders'\"}" > "$O/there.txt" || fail "asking the new server for its orders"
  python3 "$(dirname "$0")/judge.py" "$O/clients.txt" "$O/there.txt" > "$O/judged.txt" && ok "$(cat "$O/judged.txt")" || bad "$(cat "$O/judged.txt")"; }
steps(){ # tells of a landing
  say "      nobody was served for $(jq -r '.pause_ms/100|round/10' <<< "$1") s: $(jq -r '.steps|to_entries|map("\(.key|rtrimstr("_ms")|gsub("_";" ")) \(.value/10|round/100)")|join(", ")' <<< "$1") s"; }
left(){ for what in machine port network disk; do vx $what list --label "touchdown=$1" --json | jq '.. | .id? // empty'; done | wc -l; }
tm(){ local c=$1; shift; "$BIN/touchdown" "$c" "$@" --ssh "ssh $KEY -p $OLD_PORT" --parts "$BIN" --json; } # touchdown, but for approach

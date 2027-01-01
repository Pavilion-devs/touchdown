# What the tests with an old server outside and Virtax inside share. They call it with BIN_DIR OUT_DIR as their own words.
# It needs a cluster (gate/install.sh) on this machine, the world of world.sh, KVM, qemu, mtools and dosfstools.
set -uo pipefail
. "$HOME/virtax-one/env"
TESTS=$(dirname "${BASH_SOURCE[0]}")
BIN=$(realpath "$1"); mkdir -p "$2"; O=$(realpath "$2"); W=$(mktemp -d /var/tmp/td.XXXX); R=$O/results.txt; : > "$R"
say(){ echo "$*" | tee -a "$R"; }; ok(){ say "ok    $*"; }
fail(){ say "FAILED: $*"; tail -8 "$O/events.txt" "$O/touchdown.err" "$O/orders.err" 2>/dev/null | cut -c1-300; vx machine list; vx disk list; vx port list; exit 1; }
BAD=; bad(){ say "FAILED: $*"; BAD=1; } # as fail, but what comes next can still be tried
end(){ [ -z "$BAD" ] || fail "not all of it went well"; say "PASSED"; }
trap 'exec 3>&-; sleep 1; pkill -f "vx machine console"; sudo pkill -f test/client.py; kill $(jobs -p) 2>/dev/null; sudo pkill -F "$W/old.pid" 2>/dev/null; sudo rm -rf "$W"; sweep' EXIT
sweep(){ for m in $(vx machine list --json | jq -r ".. | .id? // empty"); do vx machine stop "$m" --force --wait; vx machine remove "$m" --disks all; done > /dev/null 2>&1; } # a server that landed stays, and the next test wants its name
KEY="-i $W/key -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=5 -o ServerAliveInterval=15"
OLD_AT=203.0.113.2 OLD_PORT=2222 FROM=203.0.113.2 FOLK=world SHOP=80 # where the old server is and calls from, where the clients live, and the port for them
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
folk(){ if [ -n "$FOLK" ]; then sudo ip netns exec "$FOLK" "$@"; else "$@"; fi; } # as one of the clients
own_address(){ # system: gives the old server a fixed address on a network of its own, and visitors one on another. Sets what old_server needs
  case $1 in
    debian-12) URL=https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2;;
    debian-13) URL=https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2;;
    ubuntu-22.04) URL=https://cloud-images.ubuntu.com/jammy/current/jammy-server-cloudimg-amd64.img;;
    ubuntu-24.04) URL=https://cloud-images.ubuntu.com/noble/current/noble-server-cloudimg-amd64.img;;
    ubuntu-26.04) URL=https://cloud-images.ubuntu.com/releases/26.04/release/ubuntu-26.04-server-cloudimg-amd64.img;;
    ubuntu-24.04-lvm) URL=file://$HOME/installed.img OLD_DISK=16G; [ -s "$HOME/installed.img" ] || "$TESTS/installed.sh" "$HOME/installed.img" || fail "the installer";;
  esac
  OLD_AT=198.51.100.10 OLD_PORT=22 FROM=198.51.100.10 FOLK=street VISITOR=192.0.2.7 PATIENCE=30
  in_world ip tuntap add lan0 mode tap; in_world ip addr add 198.51.100.1/24 dev lan0; in_world ip link set lan0 up
  # The one of a test before goes only some time after its namespace, and then this one would not come.
  in_world ip link del st0 2> /dev/null; sudo ip netns add street; street ip link set lo up; sudo ip link add st0 netns world type veth peer name eth0 netns street
  in_world ip addr add 192.0.2.1/24 dev st0; in_world ip link set st0 up; street ip addr add $VISITOR/24 dev eth0; street ip link set eth0 up; street ip route add default via 192.0.2.1
  in_world sysctl -qw net.ipv4.ip_forward=1; in_world iptables -t nat -A POSTROUTING -o up1 -j MASQUERADE; sudo ip route add 198.51.100.0/24 via 203.0.113.2
  NETWORK='{"version": 2, "ethernets": {"main": {"match": {"macaddress": "52:54:00:aa:bb:cc"}, "addresses": ["198.51.100.10/24"], "gateway4": "198.51.100.1", "nameservers": {"addresses": ["1.1.1.1"]}}}}'
  CARD="tap,ifname=lan0,script=no,downscript=no,model=virtio-net-pci,mac=52:54:00:aa:bb:cc"; }
packages(){ # what: the old server installs it. A mirror that stands still is left after a minute or so, and the next try asks another one
  old "WHAT='$*'; "'export DEBIAN_FRONTEND=noninteractive; get="apt-get -qq -o Acquire::Retries=2 -o Acquire::http::Timeout=15 -o Acquire::https::Timeout=15"
    for try in 1 2 3 4; do
      { [ -e /run/lists ] || { timeout -k 5 $((try * 45)) $get update && touch /run/lists; }; } && timeout -k 5 $((try * 120)) $get install -y -d $WHAT > /dev/null 2>&1 && exec $get install -y $WHAT > /dev/null 2>&1
      echo "try $try for $WHAT: its mirror did not give all" >&2; rm -f /run/lists
      grep -rlE "deb.debian.org|(archive|security).ubuntu.com" /etc/apt | xargs -r sed -i -E "s#https?://deb\.debian\.org#https://cdn-aws.deb.debian.org#; s#http://([a-z.]+\.)?(archive|security)\.ubuntu\.com#http://azure.archive.ubuntu.com#"
    done; exit 1' || fail "the old server gets no packages: $*"; }
old_server(){ # url, how qemu calls its disk, and its network: starts an old server in the world, with PostgreSQL
  ssh-keygen -q -t ed25519 -N '' -f "$W/key"; curl -fsSL --retry 3 -o "$W/image" "$1" || fail "no image"
  qemu-img convert -O raw "$W/image" "$W/old.raw"; rm "$W/image"; truncate -s "${OLD_DISK:-5G}" "$W/old.raw"
  printf 'instance-id: old\nlocal-hostname: old-server\n' > "$W/meta-data"
  printf '#cloud-config\ndisable_root: false\nusers:\n  - name: root\n    ssh_authorized_keys: ["%s"]\n' "$(cat "$W/key.pub")" > "$W/user-data"
  mkfs.vfat -n CIDATA -C "$W/seed.img" 1024 > /dev/null; mcopy -i "$W/seed.img" "$W/meta-data" "$W/user-data" ::; [ -z "${NETWORK:-}" ] || mcopy -i "$W/seed.img" - ::network-config <<< "$NETWORK"
  start_old "$2" "$3"
  old 'cloud-init status --wait > /dev/null; swapoff -a'; packages postgresql
  old 'cd /; su postgres -c "psql -qc \"create table orders (id bigserial primary key, note text)\""' || fail "installing PostgreSQL"; }
start_old(){ # how qemu calls its disk, and its network
  sudo ip netns exec world qemu-system-x86_64 -enable-kvm -cpu host -smp 2 -m "${OLD_MEMORY:-1024}" -display none -serial "file:$O/serial-old.txt" -daemonize -pidfile "$W/old.pid" \
    -drive if=none,id=d,file="$W/old.raw",format=raw,cache=none,discard=unmap -device "$1,drive=d,bootindex=1" \
    -drive if=virtio,file="$W/seed.img",format=raw,readonly=on -nic "$2" || fail "qemu"
  for _ in $(seq 90); do old true 2>/dev/null && return; sleep 1; done; fail "the old server does not start"; }
shop(){ # a service on port 80 of the old server that takes orders from others, each written down before it is confirmed
  packages python3-psycopg2
  # Debian 13 goes through all packages once in a server's first hour and then takes this away, and any server has that behind it.
  old 'systemctl disable -q --now apt-listchanges.timer 2> /dev/null; true'
  old 'cat > /usr/local/bin/orders.py; printf "[Unit]\nAfter=postgresql.service\n[Service]\nUser=postgres\nAmbientCapabilities=CAP_NET_BIND_SERVICE\nExecStart=/usr/bin/python3 /usr/local/bin/orders.py\nRestart=always\n[Install]\nWantedBy=multi-user.target\n" > /etc/systemd/system/orders.service; systemctl daemon-reload; systemctl enable -q --now orders.service' < "$TESTS/orders.py" || fail "the order service"; }
road(){ # PLACE: the old server is one that a hosting company runs somewhere else. PLACE is a folder with `key`, by which root gets in,
  # and `where`, which sets OLD_AT, OLD_PORT (for SSH), SHOP (the public port of its port 80), LINK (a UDP port of its own that can be
  # reached) and CARD_AT (its own address).
  # This machine has no address that others could dial. So it dials the old server, and opens a WireGuard link to it by which that one
  # reaches Virtax. With a cluster that has a public address none of this is needed. The visitors come from this machine to the
  # old server's public address, and know nothing else.
  . "$1/where"; install -m 600 "$1/key" "$W/key"; FOLK=
  which wg > /dev/null || sudo apt-get install -y -qq wireguard-tools > /dev/null 2>&1; old true || fail "no way to the old server"
  sudo tc qdisc del dev wan0 root 2> /dev/null; in_world tc qdisc del dev wan1 root 2> /dev/null # world.sh makes a delay up, and here the internet has its own
  sudo mkdir -p /etc/wireguard; HERE=$(wg genkey | sudo tee /etc/wireguard/here | wg pubkey); in_world ip link del road 2> /dev/null # wg may read keys only there
  THERE=$(old 'umask 77; which wg-quick > /dev/null || exit 1; swapoff -a; systemctl disable -q --now wg-quick@road 2> /dev/null; set -e; KEY=$(wg genkey); printf "[Interface]\nAddress = 10.77.0.2/30\nListenPort = '"$LINK"'\nPrivateKey = $KEY\n[Peer]\nPublicKey = '"$HERE"'\nAllowedIPs = 10.77.0.1/32, 203.0.113.1/32\n" > /etc/wireguard/road.conf; systemctl enable -q --now wg-quick@road; wg pubkey <<< "$KEY"') || fail "the link"
  in_world ip link add road type wireguard; in_world wg set road private-key /etc/wireguard/here peer "$THERE" endpoint "$OLD_AT:$LINK" persistent-keepalive 10 allowed-ips 10.77.0.2/32 || fail "our end of the link"
  in_world ip addr add 10.77.0.1/30 dev road; in_world ip link set road up; in_world sysctl -qw net.ipv4.ip_forward=1; in_world iptables -t nat -C POSTROUTING -o wan1 -j MASQUERADE 2> /dev/null || in_world iptables -t nat -A POSTROUTING -o wan1 -j MASQUERADE
  for _ in $(seq 20); do in_world ping -c 1 -W 1 10.77.0.2 > /dev/null && break; done; old "ping -c 2 -W 2 203.0.113.1" > /dev/null || fail "the old server does not reach Virtax"; say "== $(old '. /etc/os-release; echo "$PRETTY_NAME, Linux $(uname -r), $(nproc) processors, $(free -m | sed -n 2p | tr -s " " | cut -d" " -f2) MiB, $(lsblk -dno SIZE /dev/vda | tr -d " ") disk"'), $(in_world ping -c 10 -i .2 10.77.0.2 | sed -nE 's|^rtt.* = [0-9.]+/([0-9.]+)/.*|\1|p') ms away"; }
docker_shop(){ # the same in two containers, one for the orders and one for the database, which has a volume of its own
  # With Docker the kernel remembers each connection for two minutes. At 70 orders a second, with three or four connections for each,
  # the 8,192 for which a server with 1 GB has room are gone after 40 s, and then it drops what comes. So this one gets more, for good.
  # And some more that no file knows of, so that the new server can only have as much if Touchdown gives it that.
  packages docker.io
  old 'cat > /root/orders.py; systemctl disable -q --now postgresql; set -e; mkdir -p /root/shop
    echo nf_conntrack > /etc/modules-load.d/many.conf; echo net.netfilter.nf_conntrack_max=131072 > /etc/sysctl.d/90-many.conf; modprobe nf_conntrack; sysctl -qp /etc/sysctl.d/90-many.conf
    sysctl -qw net.netfilter.nf_conntrack_max=200000; mv /root/orders.py /root/shop/
    sed -i "s/\"dbname=postgres\"/\"host=db dbname=postgres user=postgres password=shop\"/" /root/shop/orders.py
    printf "FROM python:3.13-alpine\nRUN pip install -q psycopg2-binary\nCOPY orders.py /\nCMD [\"python3\", \"/orders.py\"]\n" > /root/shop/Dockerfile
    docker network create shop; docker run -d --name db --network shop --restart always -e POSTGRES_PASSWORD=shop -v orders:/var/lib/postgresql/data postgres:17-alpine
    docker build -q -t shop /root/shop; until docker exec db pg_isready -q -h 127.0.0.1 -U postgres; do sleep .5; done; docker exec db psql -U postgres -qc "create table orders (id bigserial primary key, note text)"
    docker run -d --name shop --network shop --restart always -p 80:80 shop; sync' < "$TESTS/orders.py" > "$O/docker.txt" 2>&1 || fail "the containers: $(tail -3 "$O/docker.txt")"
  ASK='docker exec db psql -U postgres -qAtc "select id from orders"'; }
clients(){ # eight of them order from the outside without a pause. When the old server is silent they try the new one, once they know where it is
  # The service was only just told to start.
  for _ in $(seq 100); do folk bash -c "exec 3<> /dev/tcp/$OLD_AT/$SHOP" 2> /dev/null && break; sleep .1; done
  : > "$O/clients.txt"; rm -f "$W/new-url"; for _ in $(seq 8); do folk python3 "$TESTS/client.py" "http://$OLD_AT:$SHOP/" "$W/new-url" ${PATIENCE:-} >> "$O/clients.txt" 2>> "$O/clients.err" & done
  for _ in $(seq 50); do sleep .2; [ "$(served)" -gt 20 ] && return; done; fail "no orders come in from the outside"; }
TRACKS='f=/proc/sys/net/netfilter/nf_conntrack; [ -e ${f}_count ] && [ "$(cat ${f}_count)" -gt 0 ] && cat ${f}_max || echo 0' # for how many connections a server has room, if it keeps track of them. This one is one of them
tracks(){ local was=$1 is; is=$(new "$TRACKS"); if [ "$was" = 0 ]; then [ "$is" = 0 ] && ok "the new server keeps no track of its connections either, so there is no list of them that could be full" || bad "the new server keeps track of up to $is connections, and the old one did not"
  else [ "$is" -ge "$was" ] && ok "the new server has room for $is connections, and the old one had for $was" || bad "the new server has room for ${is:-?} connections, and the old one had for $was"; fi; }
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
  new 'journalctl -b -o short-monotonic --no-pager | tail -4000' > "$O/new-journal.txt" 2> /dev/null # how it started, for when that was odd
  new "${ASK:-cd /; su postgres -c \"psql -qAtc 'select id from orders'\"}" > "$O/there.txt" || fail "asking the new server for its orders"
  python3 "$TESTS/judge.py" "$O/clients.txt" "$O/there.txt" > "$O/judged.txt" && ok "$(cat "$O/judged.txt")" || bad "$(cat "$O/judged.txt")"; }
steps(){ # tells of a landing
  say "      nobody was served for $(jq -r '.pause_ms/100|round/10' <<< "$1") s: $(jq -r '.steps|to_entries|map("\(.key|rtrimstr("_ms")|gsub("_";" ")) \(.value/10|round/100)")|join(", ")' <<< "$1") s"; }
left(){ for what in machine port network disk; do vx $what list --label "touchdown=$1" --json | jq '.. | .id? // empty'; done | wc -l; }
tm(){ local c=$1; shift; "$BIN/touchdown" "$c" "$@" --ssh "ssh $KEY -p $OLD_PORT" --parts "$BIN" --json; } # touchdown, but for approach

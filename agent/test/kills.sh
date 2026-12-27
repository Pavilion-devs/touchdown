#!/usr/bin/env bash
# Kills something at a moment nobody chose, in the middle of a landing, again and again: the agent, its watchdog, the
# connection to it, the receiver, or the whole old server's power.   kills.sh BIN_DIR OUT_DIR ROUNDS SEED [PLACE]
# After each it has to be so: either the old server serves and nothing of the landing is left on it, or it is fenced and
# the copy has every order that anybody was ever told of. Never both, and never something else. Needs what live-server.sh needs.
# Those with another PLACE, from 0 to 9, can run beside it.
# Power that is lost here stops the machine at once, and with it all that its memory held. What its drive had taken is kept:
# a drive that forgets what it took, without having been told to keep it, is not played.
set -uo pipefail
BIN=$(realpath "$1"); mkdir -p "$2"; O=$(realpath "$2"); ROUNDS=$3; RANDOM=$4; PLACE=${5:-0}; HERE=10.77.$PLACE.1; THERE=10.77.$PLACE.2; RECEIVER=; AGENT=; W=$(mktemp -d /var/tmp/td.XXXX); R=$O/results.txt; : > "$R"
say(){ echo "$*" | tee -a "$R"; }; ok(){ say "ok    $*"; }
fail(){ say "FAILED: $*"; tail -n 8 "$O/events.txt" "$O/agent.err" "$O/receiver.txt" 2>/dev/null; tail -n 5 "$O/rounds.txt"; exit 1; }
trap 'exec 3>&-; sudo umount "$W/mnt" 2>/dev/null; kill $(jobs -p) $(cat "$W"/*.pid 2>/dev/null) 2>/dev/null; sudo ip link del k$PLACE 2>/dev/null; rm -rf "$W"' EXIT
SSH="ssh -i $W/key -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=3 -o ServerAliveInterval=15"
start(){ qemu-system-x86_64 -enable-kvm -cpu host -smp 2 -m 1024 -display none -serial "file:$O/serial.txt" -daemonize -pidfile "$W/old.pid" -drive if=virtio,file="$W/old.raw",format=raw,cache=unsafe,discard=unmap \
    -drive if=virtio,file="$W/seed.img",format=raw,readonly=on -nic "tap,ifname=k$PLACE,script=no,downscript=no,model=virtio-net-pci,mac=52:54:00:77:00:0$PLACE"
  for _ in $(seq 400); do old true 2>/dev/null && return; sleep .25; done; fail "the old server does not start"; }
old(){ $SSH root@$THERE "$@"; }; now(){ date +%s%N; }
event(){ for _ in $(seq $(($2 * 50))); do grep -m1 "\"event\":\"$1\"" "$O/events.txt" && return; grep -q '"event":"failed"' "$O/events.txt" && return 1; sleep .02; done; return 1; }
order(){ curl -s -m "${1:-2}" http://$THERE:8000/; }; serves(){ for _ in $(seq "${1:-60}"); do [ -n "$(order 1)" ] && return 0; sleep .05; done; return 1; }

sudo ip tuntap add k$PLACE mode tap user "$(id -un)"; sudo ip addr add $HERE/30 dev k$PLACE; sudo ip link set k$PLACE up
ssh-keygen -q -t ed25519 -N '' -f "$W/key"; curl -fsSL --retry 3 -o "$W/image" https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 || fail "no image"
qemu-img convert -O raw "$W/image" "$W/old.raw"; rm "$W/image"; truncate -s 4G "$W/old.raw" "$W/copy.raw"; mkdir "$W/mnt"
printf 'instance-id: old\nlocal-hostname: old-server\n' > "$W/meta-data"; printf '#cloud-config\ndisable_root: false\nusers:\n  - name: root\n    ssh_authorized_keys: ["%s"]\n' "$(cat "$W/key.pub")" > "$W/user-data"
printf 'version: 2\nethernets:\n  main:\n    match: {macaddress: "52:54:00:77:00:0%s"}\n    addresses: [%s/30]\n' $PLACE $THERE > "$W/network-config"
mkfs.vfat -n CIDATA -C "$W/seed.img" 1024 > /dev/null; mcopy -i "$W/seed.img" "$W/meta-data" "$W/user-data" "$W/network-config" ::; start
old 'cloud-init status --wait > /dev/null; cat > /root/orders.py; printf "[Unit]\nAfter=network.target\n[Service]\nExecStart=/usr/bin/python3 /root/orders.py\n[Install]\nWantedBy=multi-user.target\n" > /etc/systemd/system/orders.service; systemctl enable -q --now orders; sync' <<'P' || fail "the orders"
import http.server, os, threading
# Writes down each order before it is confirmed, in a file that only grows.
at, lock = os.open("/srv/orders", os.O_RDWR | os.O_CREAT | os.O_APPEND), threading.Lock()
class Orders(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        with lock:
            number = os.fstat(at).st_size // 9 + 1; os.write(at, b"%8d\n" % number); os.fdatasync(at)
        body = b"%d" % number; self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def log_message(self, *_): pass
http.server.ThreadingHTTPServer(("0.0.0.0", 8000), Orders).serve_forever()
P
scp -q ${SSH#ssh} "$BIN/touchdown-agent" root@$THERE:/root/ || fail "sending the agent"; serves || fail "no orders"
cat > "$W/clients.py" <<'P' # four who order all the time, and write down the highest number they were told
import sys, threading, time, urllib.request
lock, most = threading.Lock(), 0
def client():
    global most
    while True:
        try: number = int(urllib.request.urlopen("http://" + sys.argv[1] + ":8000/", timeout=1).read())
        except (OSError, ValueError): time.sleep(.01); continue
        with lock:
            if number > most: most = number; print(number, flush=True)
for _ in range(4): threading.Thread(target=client).start()
P
python3 "$W/clients.py" $THERE > "$O/told.txt" & sleep 1
remains(){ old 'ls -d /sys/fs/bpf/touchdown /etc/touchdown-fence /etc/systemd/system/touchdown-* /etc/systemd/system/*/touchdown-* 2> /dev/null; true'; }

# An agent whose receiver is gone looks for it for two minutes, and the server serves meanwhile. That is waited for in one
# round of five, and in the others it is stopped. After that all has to be as it was before.
over(){ exec 3>&-; kill $RECEIVER; [ $what = power ] && kill $AGENT
  old "[ $((RANDOM % 5)) = 0 ] || pkill -f '^/root/touchdown-agent copy'; while pgrep -f '^/root/touchdown-agent copy' > /dev/null; do sleep .1; done"; wait $RECEIVER $AGENT
  serves || fail "round $n, $what after $delay ms: it does not serve once the agent has ended"; X=$(remains); [ -z "$X" ] || fail "round $n, $what after $delay ms: once the agent has ended something is left: $X"; } 2>/dev/null

declare -A DID ENDED; : > "$O/rounds.txt"; WHATS=(agent agent watchdog connection receiver power late); began=$SECONDS; LONG=20000
# The first one is left in peace, to see that it works and how many milliseconds it takes until it is committed.
for n in $(seq 0 "$ROUNDS"); do
  what=${WHATS[RANDOM % ${#WHATS[@]}]}; [ $n = 0 ] && what=nothing; rm -f "$W/orders"; mkfifo "$W/orders"; : > "$O/events.txt"
  KEY=$(od -An -N32 -tx1 /dev/urandom | tr -d " \n"); PORT=$((20000 + PLACE * 1000 + n % 1000)); "$BIN/touchdown-receiver" $HERE:$PORT <<< $KEY 2> "$O/receiver.txt" & RECEIVER=$!; sleep .3
  $SSH root@$THERE "/root/touchdown-agent copy / --to $HERE:$PORT --disk $W/copy.raw" < "$W/orders" > "$O/events.txt" 2> "$O/agent.err" & AGENT=$!; exec 3> "$W/orders"; echo $KEY >&3
  event copied 100 > /dev/null || fail "round $n: the first round"
  # As with `touchdown`, where a rehearsal comes first: all of the copy is read back now, and the landing has little left.
  echo cut >&3; event cut 100 > /dev/null || fail "round $n: the cut before the landing"; echo go >&3
  # Whom to kill is known before, so that it takes no longer than it has to, and the kill itself comes from the server.
  # Half of them come at any time, and half of them around the commit, which is where it matters most.
  hold=20; [ $((RANDOM % 2)) = 0 ] && delay=$((RANDOM % LONG)) || delay=$((LONG * 3 / 4 + RANDOM % (LONG / 2))); [ $what = late ] && hold=1; nap=$((delay / 1000)).$(printf %03d $((delay % 1000)))
  case $what in agent) P=$(old "pgrep -f '^/root/touchdown-agent copy'");; watchdog) P=$(old "pgrep -f 'exe watchdog'");; esac
  case $what in agent | watchdog) old "read -r _; sleep $nap; kill -9 $(echo $P)" < <(until [ -e "$W/go" ]; do sleep .01; done; echo) & KILL=$!; sleep .5;; esac
  t=$(now); echo "leave $hold" >&3; : > "$W/go"
  case $what in
    connection) sleep $nap; kill -9 $AGENT;;
    receiver) sleep $nap; kill -9 $RECEIVER;;
    power) sleep $nap; kill -9 "$(cat "$W/old.pid")";;
    late) sleep 1.$((RANDOM % 10));;
  esac & HIT=$!
  # As `touchdown` does: it says commit as soon as it hears that the server is held, whatever happens meanwhile.
  L=; for _ in $(seq $((LONG / 5 + 300))); do grep -q '"event":"landed"' "$O/events.txt" && { L=1; break; }; grep -q -E '"event":"(failed|thawed)"' "$O/events.txt" && break; kill -0 $AGENT 2>/dev/null || break; sleep .01; done
  [ -n "$L" ] && { [ $what = late ] && sleep 1.2 || sleep "0.0$((RANDOM % 10))"; echo commit >&3; } 2>/dev/null
  heard=; for _ in $(seq 150); do grep -q '"event":"fenced"' "$O/events.txt" && { heard=fenced; break; }; grep -q -E '"event":"(failed|thawed)"' "$O/events.txt" && { heard=stays; break; }; kill -0 $AGENT 2>/dev/null || break; sleep .02; done; took=$((($(now) - t) / 1000000)); [ $n = 0 ] && { LONG=$took; [ "$heard" = fenced ] || fail "an undisturbed landing is not committed"; }
  wait $HIT; [ $what = agent ] || [ $what = watchdog ] && wait $KILL; rm -f "$W/go"
  if [ $what = power ]; then while kill -0 "$(cat "$W/old.pid" 2>/dev/null)" 2>/dev/null; do sleep .05; done; rm -f "$W/old.pid"; start; fi
  # The end, as the old server tells it. One that lost its power may not know, and serves nobody until it is told.
  how=$(old '/root/touchdown-agent settle' | python3 -c 'import json,sys; print(json.loads(sys.stdin.readline())["how"])') || fail "round $n, $what after $delay ms: settle: $how"
  [ "$heard" = fenced ] && [ "$how" = stays ] && fail "round $n, $what after $delay ms: we were told that it is fenced, and then it stays"
  [ "$heard" = stays ] && [ "$how" = moved ] && fail "round $n, $what after $delay ms: we were told that it goes on, and then it has moved"
  case $how in
    stays) serves || fail "round $n, $what after $delay ms: it stays, and does not serve"; X=$(remains); [ -z "$X" ] || fail "round $n, $what after $delay ms: it stays, and something is left: $X";;
    moved | unsure) [ -z "$(order 1)" ] || fail "round $n, $what after $delay ms: it is said to be $how, and serves"; most=$(tail -1 "$O/told.txt")
      if [ $how = moved ]; then # the copy takes its place, so it has to have all that anybody was told
        # by its place, as not every kernel makes a device of each partition
        at=$(sfdisk -J "$W/copy.raw" | python3 -c 'import json,sys; print(next(p["start"] for p in json.load(sys.stdin)["partitiontable"]["partitions"] if p["node"].endswith("raw1")) * 512)'); sudo mount -o "loop,offset=$at" "$W/copy.raw" "$W/mnt" || fail "round $n: the copy cannot be read"; has=$(($(sudo stat -c %s "$W/mnt/srv/orders") / 9)); sudo umount "$W/mnt"
        [ "$has" -ge "$most" ] || fail "round $n, $what after $delay ms: the copy has $has orders, and people were told of $most"; fi
      [ "$(old '/root/touchdown-agent settle alone' | grep -c stays)" = 1 ] && serves || fail "round $n: it cannot be taken back";;
    *) fail "round $n: it says '$how'";;
  esac
  over
  [ $n = 0 ] && { [ $how = moved ] || fail "an undisturbed landing ends with $how"; say "      left in peace, a landing is committed after $LONG ms"; continue; }
  DID[$what]=$((${DID[$what]:-0} + 1)); ENDED[$how]=$((${ENDED[$how]:-0} + 1)); echo "$n $what $delay ms: ${L:+held, }${heard:-nothing heard}, $how" >> "$O/rounds.txt"
done
ok "$ROUNDS times something was killed in the middle of a landing ($(for k in "${!DID[@]}"; do printf '%s %s, ' "$k" "${DID[$k]}"; done | sed 's/, $//')), in $((SECONDS - began)) s"
ok "each time either the old server served and nothing was left on it (${ENDED[stays]:-0}), or it was fenced and the copy had all of the $(tail -1 "$O/told.txt") orders so far (${ENDED[moved]:-0}), or it did not know and served nobody (${ENDED[unsure]:-0})"
say "PASSED"

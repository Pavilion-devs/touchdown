#!/usr/bin/env bash
# Kills something at a moment nobody chose, in the middle of a landing, again and again: the agent, its watchdog, the
# connection to it, the receiver, or the whole old server's power.   kills.sh BIN_DIR OUT_DIR ROUNDS SEED [PLACE]
# After each it has to be so: either the old server serves and nothing of the landing is left on it, or it is fenced and
# the copy has every order that anybody was ever told of. Never both, and never something else. Needs what live-server.sh needs.
# Those with another PLACE, from 0 to 9, can run beside it.
set -uo pipefail
BIN=$(realpath "$1"); mkdir -p "$2"; O=$(realpath "$2"); ROUNDS=$3; RANDOM=$4; PLACE=${5:-0}; IN=$((2300 + PLACE)); WEB=$((3300 + PLACE)); RECEIVER=; AGENT=; W=$(mktemp -d /var/tmp/td.XXXX); R=$O/results.txt; : > "$R"
say(){ echo "$*" | tee -a "$R"; }; ok(){ say "ok    $*"; }
fail(){ say "FAILED: $*"; tail -n 8 "$O/events.txt" "$O/agent.err" "$O/receiver.txt" 2>/dev/null; tail -n 5 "$O/rounds.txt"; exit 1; }
trap 'exec 3>&-; sudo umount "$W/mnt" 2>/dev/null; kill $(jobs -p) $(cat "$W"/*.pid 2>/dev/null) 2>/dev/null; rm -rf "$W"' EXIT
SSH="ssh -i $W/key -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=3 -o ServerAliveInterval=15"
start(){ qemu-system-x86_64 -enable-kvm -cpu host -smp 2 -m 1024 -display none -serial "file:$O/serial.txt" -daemonize -pidfile "$W/old.pid" -drive if=virtio,file="$W/old.raw",format=raw,cache=none,discard=unmap \
    -drive if=virtio,file="$W/seed.img",format=raw,readonly=on -nic "user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:$IN-:22,hostfwd=tcp:127.0.0.1:$WEB-:8000"
  for _ in $(seq 400); do old true 2>/dev/null && return; sleep .25; done; fail "the old server does not start"; }
old(){ $SSH -p $IN root@127.0.0.1 "$@"; }; now(){ date +%s%N; }
event(){ for _ in $(seq $(($2 * 50))); do grep -m1 "\"event\":\"$1\"" "$O/events.txt" && return; grep -q '"event":"failed"' "$O/events.txt" && return 1; sleep .02; done; return 1; }
order(){ curl -s -m "${1:-2}" http://127.0.0.1:$WEB/; }; serves(){ for _ in $(seq "${1:-60}"); do [ -n "$(order 1)" ] && return 0; sleep .05; done; return 1; }

ssh-keygen -q -t ed25519 -N '' -f "$W/key"; curl -fsSL --retry 3 -o "$W/image" https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 || fail "no image"
qemu-img convert -O raw "$W/image" "$W/old.raw"; rm "$W/image"; truncate -s 4G "$W/old.raw" "$W/copy.raw"; mkdir "$W/mnt"
printf 'instance-id: old\nlocal-hostname: old-server\n' > "$W/meta-data"; printf '#cloud-config\ndisable_root: false\nusers:\n  - name: root\n    ssh_authorized_keys: ["%s"]\n' "$(cat "$W/key.pub")" > "$W/user-data"
mkfs.vfat -n CIDATA -C "$W/seed.img" 1024 > /dev/null; mcopy -i "$W/seed.img" "$W/meta-data" "$W/user-data" ::; start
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
scp -q -P $IN ${SSH#ssh} "$BIN/touchdown-agent" root@127.0.0.1:/root/ || fail "sending the agent"; serves || fail "no orders"
cat > "$W/clients.py" <<'P' # four who order all the time, and write down the highest number they were told
import sys, threading, time, urllib.request
lock, most = threading.Lock(), 0
def client():
    global most
    while True:
        try: number = int(urllib.request.urlopen("http://127.0.0.1:" + sys.argv[1] + "/", timeout=1).read())
        except (OSError, ValueError): time.sleep(.01); continue
        with lock:
            if number > most: most = number; print(number, flush=True)
for _ in range(4): threading.Thread(target=client).start()
P
python3 "$W/clients.py" $WEB > "$O/told.txt" & sleep 1
remains(){ old 'ls -d /sys/fs/bpf/touchdown /etc/touchdown-fence /etc/systemd/system/touchdown-* /etc/systemd/system/*/touchdown-* 2> /dev/null; true'; }

declare -A DID ENDED; : > "$O/rounds.txt"; WHATS=(agent agent watchdog connection receiver power late); began=$SECONDS
for n in $(seq "$ROUNDS"); do
  what=${WHATS[RANDOM % ${#WHATS[@]}]}; exec 3>&-; [ -n "$AGENT" ] && { kill $RECEIVER; wait $RECEIVER $AGENT; } 2>/dev/null; rm -f "$W/orders"; mkfifo "$W/orders"; : > "$O/events.txt"
  KEY=$(od -An -N32 -tx1 /dev/urandom | tr -d " \n"); PORT=$((20000 + PLACE * 1000 + n % 1000)); "$BIN/touchdown-receiver" 127.0.0.1:$PORT <<< $KEY 2> "$O/receiver.txt" & RECEIVER=$!; sleep .3
  $SSH -p $IN root@127.0.0.1 "/root/touchdown-agent copy / --to 10.0.2.2:$PORT --disk $W/copy.raw" < "$W/orders" > "$O/events.txt" 2> "$O/agent.err" & AGENT=$!; exec 3> "$W/orders"; echo $KEY >&3
  event copied 100 > /dev/null || fail "round $n: the first round"
  # Whom to kill is known before, so that it takes no longer than it has to, and the kill itself comes from the server.
  hold=20; delay=$((RANDOM % 900)); [ $what = late ] && hold=1
  case $what in agent) P=$(old "pgrep -f '^/root/touchdown-agent copy'");; watchdog) P=$(old "pgrep -f 'exe watchdog'");; esac
  case $what in agent | watchdog) old "read -r _; sleep $(printf '0.%03d' $delay); kill -9 $(echo $P)" < <(until [ -e "$W/go" ]; do sleep .01; done; echo) & KILL=$!; sleep .5;; esac
  echo "leave $hold" >&3; : > "$W/go"
  case $what in
    connection) sleep "$(printf '0.%03d' $delay)"; kill -9 $AGENT;;
    receiver) sleep "$(printf '0.%03d' $delay)"; kill -9 $RECEIVER;;
    power) sleep "$(printf '0.%03d' $delay)"; kill -9 "$(cat "$W/old.pid")";;
    late) sleep 1.$((RANDOM % 10));;
  esac & HIT=$!
  # As `touchdown` does: it says commit as soon as it hears that the server is held, whatever happens meanwhile.
  L=; for _ in $(seq 300); do grep -q '"event":"landed"' "$O/events.txt" && { L=1; break; }; grep -q -E '"event":"(failed|thawed)"' "$O/events.txt" && break; kill -0 $AGENT 2>/dev/null || break; sleep .01; done
  [ -n "$L" ] && { [ $what = late ] && sleep 1.2 || sleep "0.0$((RANDOM % 10))"; echo commit >&3; } 2>/dev/null
  heard=; for _ in $(seq 150); do grep -q '"event":"fenced"' "$O/events.txt" && { heard=fenced; break; }; grep -q -E '"event":"(failed|thawed)"' "$O/events.txt" && { heard=stays; break; }; kill -0 $AGENT 2>/dev/null || break; sleep .02; done
  wait $HIT; [ $what = agent ] || [ $what = watchdog ] && wait $KILL; rm -f "$W/go"
  if [ $what = power ]; then while kill -0 "$(cat "$W/old.pid" 2>/dev/null)" 2>/dev/null; do sleep .05; done; rm -f "$W/old.pid"; start; fi
  # The end, as the old server tells it. One that lost its power may not know, and serves nobody until it is told.
  how=$(old '/root/touchdown-agent settle' | python3 -c 'import json,sys; print(json.loads(sys.stdin.readline())["how"])') || fail "round $n, $what after $delay ms: settle: $how"
  [ "$heard" = fenced ] && [ "$how" = stays ] && fail "round $n, $what after $delay ms: we were told that it is fenced, and then it stays"
  case $how in
    stays) serves || fail "round $n, $what after $delay ms: it stays, and does not serve"; X=$(remains); [ -z "$X" ] || fail "round $n, $what after $delay ms: it stays, and something is left: $X";;
    moved | unsure) [ -z "$(order 1)" ] || fail "round $n, $what after $delay ms: it is said to be $how, and serves"; most=$(tail -1 "$O/told.txt")
      if [ $how = moved ]; then # the copy takes its place, so it has to have all that anybody was told
        L=$(sudo losetup -fP --show "$W/copy.raw"); for p in "$L"p1; do sudo mount "$p" "$W/mnt" || fail "round $n: the copy cannot be read"; done; has=$(($(sudo stat -c %s "$W/mnt/srv/orders") / 9)); sudo umount "$W/mnt"; sudo losetup -d "$L"
        [ "$has" -ge "$most" ] || fail "round $n, $what after $delay ms: the copy has $has orders, and people were told of $most"; fi
      [ "$(old '/root/touchdown-agent settle alone' | grep -c stays)" = 1 ] && serves || fail "round $n: it cannot be taken back";;
    *) fail "round $n: it says '$how'";;
  esac
  DID[$what]=$((${DID[$what]:-0} + 1)); ENDED[$how]=$((${ENDED[$how]:-0} + 1)); echo "$n $what $delay ms: ${heard:-nothing heard}, $how" >> "$O/rounds.txt"
done
ok "$ROUNDS times something was killed in the middle of a landing ($(for k in "${!DID[@]}"; do printf '%s %s, ' "$k" "${DID[$k]}"; done | sed 's/, $//')), in $((SECONDS - began)) s"
ok "each time either the old server served and nothing was left on it (${ENDED[stays]:-0}), or it was fenced and the copy had all of the $(tail -1 "$O/told.txt") orders so far (${ENDED[moved]:-0}), or it did not know and served nobody (${ENDED[unsure]:-0})"
say "PASSED"

# Part of live-server.sh: who still comes to the old server's address after a landing is served by the new server.
# The old server gets a second network card, and people reach it by that one, from a network of their own. The new server
# is a third network, with a firewall that lets in only what the services need, and with a container.
# With `road` as the fifth word, the old server reaches the new one only by a WireGuard link of its own, which ends at this machine
# and has another port after each start.
ROAD=${5:-}; say "== the way on${ROAD:+, through a WireGuard link of the old server\'s own}"
OLD=203.0.113.10; VISITOR=198.51.100.7; NEW=192.0.2.20
on(){ sudo ip netns exec "$@"; }
place(){ sudo ip netns add "$1"; sudo ip -n "$1" link set lo up; sudo ip link add "$1-0" type veth peer name eth0 netns "$1"; sudo ip addr add "$3/24" dev "$1-0"; sudo ip link set "$1-0" up
  sudo ip -n "$1" addr add "$2/24" dev eth0; sudo ip -n "$1" link set eth0 up; sudo ip -n "$1" route add default via "$3"; }
for name in visitor new box; do sudo ip netns del $name; sudo ip link del $name-0; done 2> /dev/null; sudo ip link del td0 2> /dev/null; sudo ip link del tdroad 2> /dev/null # of an earlier run on this machine
trap 'sudo ip link del tdroad 2> /dev/null; sudo pkill -f "$W/serve.py"; clean' EXIT # other tests here use its address too
sudo ip tuntap add td0 mode tap user "$(id -un)"; sudo ip addr add 203.0.113.1/24 dev td0; sudo ip link set td0 up
place visitor $VISITOR 198.51.100.1; place new $NEW 192.0.2.1
sudo sysctl -qw net.ipv4.ip_forward=1; sudo iptables -I FORWARD -j ACCEPT; sudo modprobe wireguard; which wg > /dev/null || sudo apt-get install -y -qq wireguard-tools > /dev/null
sudo ip netns add box; sudo ip -n box link set lo up; sudo ip -n new link add box0 type veth peer name eth0 netns box; sudo ip -n new addr add 172.30.0.1/24 dev box0; sudo ip -n new link set box0 up
sudo ip -n box addr add 172.30.0.2/24 dev eth0; sudo ip -n box link set eth0 up; sudo ip -n box route add default via 172.30.0.1; on new sysctl -qw net.ipv4.ip_forward=1 net.ipv4.conf.all.rp_filter=1
on new nft -f - <<'T' || fail "the new server's firewall"
table inet filter {
  chain input { type filter hook input priority 0; policy drop; ct state established,related accept; iif "lo" accept; tcp dport { 22, 80 } accept; udp dport 5353 accept; icmp type echo-request accept; }
}
table ip nat {
  chain prerouting { type nat hook prerouting priority -100; fib daddr type local tcp dport 81 dnat to 172.30.0.2:81; }
  chain postrouting { type nat hook postrouting priority 100; ip saddr 172.30.0.0/24 oifname != "box0" masquerade; }
}
T
cat > "$W/serve.py" <<'P' # NAME ADDRESS PORT: says who it is and who asks, sends 20 MB, or takes as much as it is given
import hashlib, http.server, sys, time
name, address, port = sys.argv[1:]; blob = bytes(range(256)) * 80000
class Serve(http.server.BaseHTTPRequestHandler):
    def answer(self, body):
        self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def do_GET(self): self.path == "/late" and time.sleep(3); self.answer(blob if self.path == "/blob" else f"{name} {self.client_address[0]}".encode())
    def do_POST(self): self.answer(hashlib.sha256(self.rfile.read(int(self.headers["Content-Length"]))).hexdigest().encode())
    def log_message(self, *_): pass
http.server.ThreadingHTTPServer.request_queue_size = 100; http.server.ThreadingHTTPServer((address, int(port)), Serve).serve_forever()
P
cat > "$W/wait.py" <<'P' # holds a connection on which nothing is said, and tells how it ends and after how long
import socket, sys, time
s = socket.create_connection((sys.argv[1], int(sys.argv[2])), 5); print("held", flush=True); s.settimeout(300); began = time.time()
try: how = "closed" if not s.recv(1) else "said something"
except Exception as why: how = type(why).__name__
print(how, round(time.time() - began, 1), flush=True)
P
cat > "$W/half.py" <<'P' # asks something by a port of its own, and tells how that ends and when
import socket, sys, time
s = socket.socket(); s.bind(("", int(sys.argv[3]))); s.connect((sys.argv[1], int(sys.argv[2]))); s.sendall(b"GET / HTTP/1.0\r\n\r\n"); print("asked", flush=True); s.settimeout(60)
try: how = "answered" if s.recv(1) else "closed"
except Exception as why: how = type(why).__name__
print(how, f"{time.time():.3f}", flush=True)
P
on new python3 "$W/serve.py" new 0.0.0.0 80 & on box python3 "$W/serve.py" box 0.0.0.0 81 &
visit(){ on visitor curl -s -m "${2:-5}" "http://$OLD:${1:-80}/"; }
blob(){ on visitor curl -s -m 20 "http://$OLD:$1/blob" | sha256sum | cut -c1-64; }; give(){ on visitor curl -s -m 20 --data-binary "@$W/blob" "http://$OLD:$1/"; }
python3 -c 'import sys; sys.stdout.buffer.write(bytes(range(256)) * 80000)' > "$W/blob"; SUM=$(sha256sum < "$W/blob" | cut -c1-64)

# The second card, set up by the server itself at each start.
NIC2="-nic tap,ifname=td0,script=no,downscript=no,model=virtio-net-pci,mac=52:54:00:aa:bb:cc"; again shutdown
old 'cat > /root/serve.py; cat > /root/net.sh <<T
c=\$(basename \$(dirname \$(grep -l 52:54:00:aa:bb:cc /sys/class/net/*/address))); ip link set \$c up; ip addr replace 203.0.113.10/24 dev \$c; ip route replace 198.51.100.0/24 via 203.0.113.1; ip route replace 192.0.2.0/24 via 203.0.113.1
T
printf "[Unit]\nBefore=network.target\n[Service]\nType=oneshot\nRemainAfterExit=yes\nExecStart=/bin/sh /root/net.sh\n[Install]\nWantedBy=multi-user.target\n" > /etc/systemd/system/net2.service
printf "[Service]\nExecStart=/usr/bin/python3 /root/serve.py old 0.0.0.0 80\n[Install]\nWantedBy=multi-user.target\n" > /etc/systemd/system/shop.service; systemctl enable -q --now net2 shop; sync' < "$W/serve.py" || fail "the second card"
if [ -n "$ROAD" ]; then
  R1=$(wg genkey); R2=$(wg genkey); sudo mkdir -p /etc/wireguard; sudo install -m 600 /dev/stdin /etc/wireguard/tdroad <<< "$R1"; sudo ip link add tdroad type wireguard; sudo wg set tdroad listen-port 51871 private-key /etc/wireguard/tdroad peer "$(wg pubkey <<< "$R2")" allowed-ips 10.77.0.2/32 && sudo ip addr add 10.77.0.1/30 dev tdroad && sudo ip link set tdroad mtu 1420 up || fail "our end of the link"
  old 'umask 77; which wg > /dev/null || apt-get install -y -qq wireguard-tools > /dev/null 2>&1; cat > /root/road.conf; echo "ip link add road type wireguard; wg setconf road /root/road.conf; ip addr add 10.77.0.2/30 dev road; ip link set road mtu 1420 up; ip route replace 192.0.2.20/32 dev road" >> /root/net.sh; sync; systemctl restart net2' <<< "[Interface]
PrivateKey = $R2
[Peer]
PublicKey = $(wg pubkey <<< "$R1")
Endpoint = 203.0.113.1:51871
AllowedIPs = 10.77.0.1/32, 192.0.2.20/32
PersistentKeepalive = 5"
  goes(){ old "ip route get $NEW" | grep -q "dev road" && old "ping -c 1 -W 2 $NEW" > /dev/null; }; soon goes || fail "the old server does not reach the new one by the link: $(old 'wg show; ip route')"
fi
C2=$(old 'basename $(dirname $(grep -l 52:54:00:aa:bb:cc /sys/class/net/*/address))'); is(){ [ "$(visit "${2:-80}")" = "$1 $VISITOR" ]; }
soon is old || fail "people do not reach the old server: $(visit)"
# What passes each stop on the way, for when it does not arrive.
watch(){ "${@:2}" timeout 200 tcpdump -n -l -c 300 -i "$1" 'ip and not port 22' > "$O/seen-$1.txt" 2> /dev/null & }
stops(){ sleep 1; for at in td0 new-0 touchdown; do echo "-- $at"; tail -n 14 "$O/seen-$at.txt" | cut -c1-170; done; echo "-- the old server"; old "ip -s link show touchdown; tc -s filter show dev $C2 ingress; tc -s filter show dev touchdown ingress; tc -s qdisc show dev touchdown; ip neigh; ip route; /root/touchdown-agent visitors; nstat -az 2> /dev/null | grep -i -E 'NoRoute|InDiscards|OutDiscards|ReversePath|CsumErrors' | grep -v ' 0 '"
  echo "-- the new one"; on new sh -c 'ip rule; ip route show table 17462; ip -s link show touchdown; wg show; nft list ruleset; ss -ltn; conntrack -L 2> /dev/null; nstat -asz TcpExtIPReversePathFilter TcpExtListenDrops TcpInCsumErrors IpInAddrErrors IpInDiscards IpOutNoRoutes'; }
hex(){ base64 -d <<< "$1" | od -An -v -tx1 | tr -d ' \n'; }; A=$(wg genkey); B=$(wg genkey); PSK=$(hex "$(wg genkey)")
end(){ printf '{"private":"%s","peer":"%s","shared":"%s","to":"%s","card":"%s","addresses":["%s"]%s}' "$(hex "$1")" "$(hex "$(wg pubkey <<< "$2")")" "$PSK" "$NEW:17462" "$3" $OLD "${4:-}"; }
end "$B" "$A" eth0 ',"tracks":4096' > "$W/new.json"; T=$(end "$A" "$B" "$C2")
for _ in 1 2; do on new "$BIN/touchdown-fitter" tunnel "$W/new.json" > "$O/tunnel.txt" || fail "the new server's end: $(cat "$O/tunnel.txt")"; done # twice, as at a second start of the unit
is old || fail "the new server's end leads people away before the landing"
watch td0 sudo; watch new-0 sudo; watch touchdown sudo ip netns exec new
[ "$(on new ip rule | grep -c -E "lookup (local|main|17462)|blackhole")" = 6 ] || fail "the new server's rules: $(on new ip rule)"
say "      it has: $(old 'for p in nft iptables; do command -v $p; done; modinfo -F filename wireguard' | tr '\n' ' ')"
remains(){ old "ls -d /sys/class/net/touchdown /sys/fs/bpf/touchdown /etc/touchdown-fence /etc/systemd/system/touchdown-* /etc/systemd/system/*/touchdown-* 2> /dev/null; tc filter show dev $C2 ingress 2> /dev/null"; }

# Asked over a connection from before, as a login writes to the disk on some systems, and waits while that is held.
agent; echo "tunnel $T" >&3; mkfifo "$W/look"; $SSH -p 2222 root@127.0.0.1 "read -r _; tc filter show dev $C2 ingress" < "$W/look" > "$W/filters" & LOOK=$!; exec 4> "$W/look"; sleep 1
echo 'leave 60' >&3; event landed 60 > /dev/null || fail "leaving"; echo now >&4; wait $LOOK; exec 4>&-
[ "$(grep -c way_on "$W/filters")" = 1 ] || fail "the way on is not in place: $(cat "$W/filters")"; visit 80 1 && fail "the old server answers while it is held"
echo thaw >&3; event thawed 10 > /dev/null || fail "thaw"; soon is old || fail "called off, and people are not served"; [ -z "$(remains)" ] || fail "called off, and something is left: $(remains)"
ok "called off: the old server serves as before, and nothing is left of the way on"

# The program answers this one while the server is held, and closes it. So nobody has that connection any more when it is to be ended.
(on visitor curl -s -m 60 -o /dev/null -w '%{time_total}' "http://$OLD/late" > "$W/late"; echo " $?" >> "$W/late") & LATE=$!
on visitor python3 "$W/wait.py" $OLD 80 > "$O/wait.txt" & soon grep -q held "$O/wait.txt" || fail "a connection that waits"
# This one thinks that it is connected, and the old server has not heard that yet when it is held. It then says it again after longer and longer times.
on visitor nft "table ip half { chain output { type filter hook output priority 0; tcp sport 40999 tcp flags & (syn | ack) == ack drop; }; }" || fail "a connection that is only half there"
on visitor python3 "$W/half.py" $OLD 80 40999 > "$O/half.txt" & soon grep -q asked "$O/half.txt" || fail "a connection that is only half there"
# This one knocks after 0, 1, 3 and 7 s by itself. The way opens after 3.5 s, and then nobody should have to wait for the next time.
echo 'leave 60' >&3; event landed 60 2 > /dev/null || fail "leaving"; on visitor nft delete table ip half; (visit 80 30; date +%s.%N > "$W/served") > "$W/during" & DURING=$!; sleep 3.5
echo commit >&3; event fenced 10 > /dev/null || fail "commit"; event left 20 > /dev/null || fail "leaving"; visit 80 1 && fail "somebody answers before the new server is open"
# The first hello of the old server is lost, as it was in 3 of our landings. By itself WireGuard says the next one after 5 s.
on new nft "table ip lost { chain first { type filter hook prerouting priority -300; udp dport 17462 quota until 200 bytes counter drop; }; }" || fail "a hello that is lost"
OPENS=$(date +%s.%N); echo opened >&3; E=$(event way_on 20) || fail "nobody is passed on: $(grep no_way_on "$O/events.txt")"; [ "$(of "$E" met)" = True ] || fail "the two servers do not meet: $(on new wg show) $(on new nft list table ip touchdown_way) $(old 'ip -s link show touchdown')"
is new || fail "people do not get to the new server, or it does not see who they are: $(visit) $(stops 2>&1 | tee "$O/stops.txt")"; wait $DURING; [ "$(cat "$W/during")" = "new $VISITOR" ] || fail "who came during the pause got: $(cat "$W/during")"
ok "committed: who comes to the old address is served by the new server, which sees who they are. So is who came during the pause, without an error"
SOON=$(echo "$(cat "$W/served") - $OPENS" | bc); [ "$(echo "$SOON < 1.5" | bc)" = 1 ] && [ "$(on new nft list table ip lost | grep -o 'packets [0-9]*')" = "packets 1" ] && ok "they are served $(printf %.2f "$SOON") s after the way is opened, though the old server's first hello was lost, as it says another soon, kept their first packet and knocks for them" || fail "who came during the pause waits $SOON s more"
soon grep -q -E 'Reset|closed' "$O/wait.txt" || fail "a connection that waited still does: $(cat "$O/wait.txt")"; ok "connections from before were ended ($(of "$E" ended)), so nobody waits for an answer that never comes: $(tail -1 "$O/wait.txt") s"
soon grep -q "[0-9]$" "$O/half.txt"; read -r HOW TOLD <<< "$(tail -1 "$O/half.txt")"; TOLD=$(echo "${TOLD:-0} - $OPENS" | bc); [ "$HOW" = ConnectionResetError ] && [ "$(echo "$TOLD < 1.2" | bc)" = 1 ] && ok "nor does the one who was connected only by their own account: they hear that it is over $(printf %.2f "$TOLD") s after the way is opened" || fail "who was connected only by their own account: $HOW $TOLD s after the way is opened"
wait $LATE; read -r TOOK HOW < "$W/late"; [ "$HOW" = 56 ] && [ "$(echo "$TOOK < 15" | bc)" = 1 ] && ok "neither does the one whom a program answered while nothing got out: that connection was reset after $TOOK s" || fail "a visitor who was answered while nothing got out: curl ended with $HOW after $TOOK s"
is box 81 || fail "a container is not reached: $(visit 81)"; for port in 80 81; do [ "$(blob $port)" = "$SUM" ] || fail "20 MB from port $port"; [ "$(give $port)" = "$SUM" ] || fail "20 MB to port $port"; done; ok "a container behind the new server's own rules is reached too, and 20 MB come and go whole, both ways"
on new python3 -c "
import socket
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.bind(('$OLD', 5353))
while True: d, a = s.recvfrom(100); s.sendto(d + a[0].encode(), a)" & sleep .5
U=$(on visitor python3 -c "
import socket
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.settimeout(3); s.sendto(b'hi ', ('$OLD', 5353)); print(s.recvfrom(100)[0].decode())"); [ "$U" = "hi $VISITOR" ] && on visitor ping -c 1 -W 2 $OLD > /dev/null && ok "UDP and pings are passed on as well" || fail "UDP or pings: $U"
cat > "$W/claim.py" <<'P' # FROM TO PORT WORD: sends a word that claims to come from somebody else
import socket, struct, sys
f, t, port, word = sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4].encode()
s = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_RAW)
s.sendto(struct.pack("!BBHHHBBH4s4s", 0x45, 0, 28 + len(word), 0, 0, 64, 17, 0, socket.inet_aton(f), socket.inet_aton(t)) + struct.pack("!HHHH", 5000, port, 8 + len(word), 0) + word, (t, 0))
P
on new timeout 6 python3 -uc "
import socket
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.bind(('$NEW', 5353))
while True: print(s.recv(100).decode())" > "$O/claims.txt" & sleep .5; for who in "$OLD the-old-server" "198.51.100.9 somebody"; do sudo python3 "$W/claim.py" ${who% *} $NEW 5353 "${who#* }"; done
soon grep -q somebody "$O/claims.txt" && ! grep -q the-old-server "$O/claims.txt" && ok "a packet from outside that only claims to come from the old server is dropped" || fail "who claims to be the old server is listened to: $(cat "$O/claims.txt")"
for _ in $(seq 40); do is new || fail "one of many was not served"; done; V=$(old '/root/touchdown-agent visitors'); [ "$(of "$V" number)" -ge 40 ] || fail "it does not count who comes: $V"
[[ $(of "$V" who) == "[{"*"$VISITOR"* ]] || fail "it does not say who comes: $V"
[ "$(curl -s -m 3 "http://$NEW/")" = "new 192.0.2.1" ] && old true && ok "$(of "$V" number) connections were counted. The new address works beside it, and we still reach the old server ourselves" || fail "the new address, or the old server for us"

# The same with a new server that has no firewall and no container, as the old one had none. Its kernel is not to begin to keep a list
# of all connections: that has little room on a small server, and once it is full the kernel drops who comes.
on new nft flush ruleset; end "$B" "$A" eth0 > "$W/plain.json"; on new ip rule del priority 17462; on new "$BIN/touchdown-fitter" tunnel "$W/plain.json" > "$O/tunnel-plain.txt" || fail "the new server's end without a firewall: $(cat "$O/tunnel-plain.txt")"
sudo conntrack -V > /dev/null 2>&1 || sudo apt-get install -y -qq conntrack > /dev/null 2>&1; on new conntrack -F 2> /dev/null
# The new server's end is another one now. The old one only notices that after 15 s without an answer, and then says hello.
t=$SECONDS; until is new; do [ $((SECONDS - t)) -lt 40 ] || fail "without a firewall nobody is served: $(stops 2>&1 | tee "$O/stops.txt" | tail -30)"; done; say "      the two met again after $((SECONDS - t)) s"
for _ in $(seq 40); do is new || fail "without a firewall one of many was not served: $(stops 2>&1 | tee "$O/stops.txt" | tail -30)"; done
[ "$(blob 80)" = "$SUM" ] && [ "$(give 80)" = "$SUM" ] && on visitor ping -c 1 -W 2 $OLD > /dev/null && [ "$(curl -s -m 3 "http://$NEW/")" = "new 192.0.2.1" ] || fail "without a firewall 20 MB do not come and go whole, or no ping, or not at the new address"
[ "$(on box curl -s -m 3 "http://$OLD/")" = "new 172.30.0.2" ] || fail "who asks for the old address from a network behind the new server gets no answer: $(on new ip rule) $(on new ip route show table all)"
TRACKED=$(on new cat /proc/sys/net/netfilter/nf_conntrack_count); [ "$TRACKED" = 0 ] && ok "a new server without a firewall is reached both ways too, also from a network of its own, and does not begin to keep track of connections" || fail "the new server keeps track of $TRACKED connections, which the old one did not: $(on new nft list ruleset)"
on new conntrack -F 2> /dev/null

if [ -n "$ROAD" ]; then
  gate(){ old 'wg show road listen-port'; }; WAS=$(gate); old 'ip link del road; systemctl restart net2'; soon is new && [ "$(gate)" != "$WAS" ] || fail "the old server's own link was made anew, and people do not get to the new server: port $WAS, now $(gate); $(visit)"
  ok "the old server's own link was made anew and has another port, and people are still passed on"
fi
again shutdown; soon is new || fail "after a restart of the old server people do not get to the new one: $(remains)"; ok "after a restart of the old server people are passed on again"
[ "$(settle alone)" = stays ] && soon is old && [ -z "$(remains)" ] && again shutdown && soon is old && ok "taken back for good, the old server serves again, and nothing is left" || fail "taking it back: $(visit) $(remains)"

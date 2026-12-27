#!/usr/bin/env bash
# Lands a server on real Virtax whose visitors know nothing but its old address.   old-address.sh BIN_DIR OUT_DIR SYSTEM [docker]
# The server has a fixed address on a network of its own, and the visitors come from another one. They wait as long as a browser
# does, and write down each time that something went wrong. With `docker` the service and its database are containers.
SYSTEM=${3:-debian-12}; . "$(dirname "$0")/common.sh"
case $SYSTEM in
  debian-12) URL=https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2;;
  ubuntu-22.04) URL=https://cloud-images.ubuntu.com/jammy/current/jammy-server-cloudimg-amd64.img;;
  ubuntu-24.04) URL=https://cloud-images.ubuntu.com/noble/current/noble-server-cloudimg-amd64.img;;
esac
OLD_AT=198.51.100.10 OLD_PORT=22 FROM=198.51.100.10 FOLK=street VISITOR=192.0.2.7 PATIENCE=30
in_world(){ sudo ip netns exec world "$@"; }; street(){ sudo ip netns exec street "$@"; }
in_world ip tuntap add lan0 mode tap; in_world ip addr add 198.51.100.1/24 dev lan0; in_world ip link set lan0 up
sudo ip netns add street; street ip link set lo up; sudo ip link add st0 netns world type veth peer name eth0 netns street
in_world ip addr add 192.0.2.1/24 dev st0; in_world ip link set st0 up; street ip addr add $VISITOR/24 dev eth0; street ip link set eth0 up; street ip route add default via 192.0.2.1
in_world sysctl -qw net.ipv4.ip_forward=1; in_world iptables -t nat -A POSTROUTING -o up1 -j MASQUERADE; sudo ip route add 198.51.100.0/24 via 203.0.113.2
NETWORK='{"version": 2, "ethernets": {"main": {"match": {"macaddress": "52:54:00:aa:bb:cc"}, "addresses": ["198.51.100.10/24"], "gateway4": "198.51.100.1", "nameservers": {"addresses": ["1.1.1.1"]}}}}'
CARD="tap,ifname=lan0,script=no,downscript=no,model=virtio-net-pci,mac=52:54:00:aa:bb:cc"
old_server "$URL" virtio-blk-pci "$CARD"; [ "${4:-}" = docker ] && docker_shop || shop; clients
say "== $SYSTEM, Linux $(old uname -r)${4:+, with $4}"
asks(){ street curl -s -m "${1:-5}" -o /dev/null -D - "http://$OLD_AT/" -d '' | tr -d '\r' | sed -n "s/^X-$2: //p"; }
troubles(){ grep -c "^# [0-9]" "$O/clients.txt"; }; waited(){ grep "^# waited" "$O/clients.txt" | cut -d' ' -f3 | sort -n | tail -1; }
WAS=$(asks 5 Start); [ -n "$WAS" ] || fail "the old server does not say who it is"

approach shop --open 80 --open 22 --pause 60; PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"; jq -r '.changes[]' <<< "$E" | sed 's/^/      changed: /' | tee -a "$R"
flows || fail "nobody is served during the approach"; [ "$(troubles)" = 0 ] || fail "visitors had trouble before the landing: $(grep '^# [0-9]' "$O/clients.txt" | tail -3)"
echo land >&3; E=$(event landed 200) || fail "the landing"; steps "$E"; V=$(event way_on 30) || fail "nobody is passed on: $(grep no_way_on "$O/events.txt")"; [ "$(of "$V" met)" = true ] || fail "the two servers do not meet: $V $(old 'ip -s link show touchdown')"; wait $T || fail "touchdown did not end well"
flows 200 || fail "nobody who comes to the old address is served: $(tail -3 "$O/clients.txt")"; IS=$(asks 5 Start); [ -n "$IS" ] && [ "$IS" != "$WAS" ] || fail "the old address is still the old server's"
ok "visitors who know only the old address are served by the new server. $(troubles) of their requests failed, and the longest wait was $(waited) s"; grep '^# [0-9]' "$O/clients.txt" | sed -E 's/^# [0-9.]+ //; s/ after.*//' | sort | uniq -c | sed 's/^/      /' | tee -a "$R"
[ "$(asks 5 From)" = $VISITOR ] && ok "the new server sees who they are" || bad "the new server takes a visitor for $(asks 5 From)"; judge
[ "$(old 'cat /proc/sys/kernel/random/boot_id')" = "$WAS" ] && ok "we still reach the old server by SSH" || fail "we do not reach the old server"
[ "$(street ssh $KEY root@$OLD_AT 'cat /proc/sys/kernel/random/boot_id')" = "$IS" ] && ok "others who come by SSH get to the new server, though that port was not asked for by name" || bad "SSH from elsewhere gets to $(street ssh $KEY root@$OLD_AT hostname 2>&1 | tail -1)"
S=$(tm visitors root@$OLD_AT) && [ "$(of "$S" number)" -gt 20 ] && ok "it counted $(of "$S" number) of them, the last one $(of "$S" seconds_ago) s ago" || bad "visitors: $S"

say "== the old server is started again, and after that the new one"
sudo pkill -9 -F "$W/old.pid"; sleep 2; sudo rm -f "$W/old.pid"; t=$(now); start_old virtio-blk-pci "$CARD"; flows 400 || fail "after a loss of power of the old server nobody is passed on"; ok "the old server lost its power and started again, and passes people on $(since "$t") s later"; [ "$(asks 5 Start)" = "$IS" ] || fail "the old server serves again itself"
new 'systemctl reboot' 2> /dev/null; sleep 5; t=$(now); for _ in $(seq 60); do N=$(asks 2 Start); [ -n "$N" ] && [ "$N" != "$IS" ] && break; sleep 1; done; [ -n "$N" ] && [ "$N" != "$IS" ] && [ "$N" != "$WAS" ] && ok "so does the new one, and people get there again after $(since "$t") s" || fail "after a restart of the new server nobody gets there: '$N' $(new 'systemctl status --no-pager touchdown-tunnel.service' | tail -5)"
new 'systemctl try-restart systemd-networkd NetworkManager docker 2> /dev/null; true'; sleep 3; [ -n "$(asks 5 Start)" ] && [ "$(new 'ip rule | grep -c "lookup local"')" = 1 ] && ok "and after its network was set up again in the middle of it all" || bad "after a restart of its network nobody gets there: $(new 'ip rule; ip route show table 17462')"

say "== the new server is lost for good, and the old one takes over again"
M=$(of "$E" machine); vx machine stop "$M" --force --wait > /dev/null; vx machine remove "$M" --disks all > /dev/null
S=$(tm settle root@$OLD_AT --name shop --take-back) && [ "$(of "$S" server)" = old ] || fail "taking back: $S"; [ -n "$(asks 10 Start)" ] && [ -z "$(traces)" ] && ok "it serves by itself, and nothing is left on it" || fail "it does not serve again, or something is left: $(traces)"
end

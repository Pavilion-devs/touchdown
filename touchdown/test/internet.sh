#!/usr/bin/env bash
# Lands a server that a hosting company runs somewhere else, over the real internet.   internet.sh BIN_DIR OUT_DIR PLACE
# PLACE is a folder with `key`, by which root gets in, and `where`, which sets OLD_AT, OLD_PORT (for SSH), SHOP (the public port of
# its port 80), LINK (a UDP port of its own that can be reached) and CARD_AT (its own address). It takes orders on port 80, as shop() in common.sh sets it up.
# This machine has no address that others could dial. So it dials the old server, and opens a WireGuard link to it by which that one
# reaches Virtax. With a cluster that has a public address none of this is needed. The visitors come from this machine to the
# old server's public address, and know nothing else.
. "$(dirname "$0")/common.sh"; . "$3/where"; install -m 600 "$3/key" "$W/key"
which wg > /dev/null || sudo apt-get install -y -qq wireguard-tools > /dev/null 2>&1; old true || fail "no way to the old server"
sudo tc qdisc del dev wan0 root 2> /dev/null; in_world tc qdisc del dev wan1 root 2> /dev/null # world.sh makes a delay up, and here the internet has its own
sudo mkdir -p /etc/wireguard; HERE=$(wg genkey | sudo tee /etc/wireguard/here | wg pubkey); in_world ip link del road 2> /dev/null # wg may read keys only there
THERE=$(old 'umask 77; which wg-quick > /dev/null || exit 1; swapoff -a; systemctl disable -q --now wg-quick@road 2> /dev/null; set -e; KEY=$(wg genkey); printf "[Interface]\nAddress = 10.77.0.2/30\nListenPort = '"$LINK"'\nPrivateKey = $KEY\n[Peer]\nPublicKey = '"$HERE"'\nAllowedIPs = 10.77.0.1/32, 203.0.113.1/32\n" > /etc/wireguard/road.conf; systemctl enable -q --now wg-quick@road; wg pubkey <<< "$KEY"') || fail "the link"
in_world ip link add road type wireguard; in_world wg set road private-key /etc/wireguard/here peer "$THERE" endpoint "$OLD_AT:$LINK" persistent-keepalive 10 allowed-ips 10.77.0.2/32 || fail "our end of the link"
in_world ip addr add 10.77.0.1/30 dev road; in_world ip link set road up; in_world sysctl -qw net.ipv4.ip_forward=1; in_world iptables -t nat -C POSTROUTING -o wan1 -j MASQUERADE 2> /dev/null || in_world iptables -t nat -A POSTROUTING -o wan1 -j MASQUERADE
for _ in $(seq 20); do in_world ping -c 1 -W 1 10.77.0.2 > /dev/null && break; done; old "ping -c 2 -W 2 203.0.113.1" > /dev/null || fail "the old server does not reach Virtax"; say "== $(old '. /etc/os-release; echo "$PRETTY_NAME, Linux $(uname -r), $(nproc) processors, $(free -m | sed -n 2p | tr -s " " | cut -d" " -f2) MiB, $(lsblk -dno SIZE /dev/vda | tr -d " ") disk"'), $(in_world ping -c 10 -i .2 10.77.0.2 | sed -nE 's|^rtt.* = [0-9.]+/([0-9.]+)/.*|\1|p') ms away"
FROM=203.0.113.2
asks(){ curl -s -m "${1:-5}" -o /dev/null -D - "http://$OLD_AT:$SHOP/" -d '' | tr -d '\r' | sed -n "s/^X-$2: //p"; }
troubles(){ grep -c "^# [0-9]" "$O/clients.txt"; }; waited(){ grep "^# waited" "$O/clients.txt" | cut -d' ' -f3 | sort -n | tail -1; }
WAS=$(asks 5 Start); [ -n "$WAS" ] || fail "the old server does not say who it is"; VISITOR=$(asks 5 From)
"$BIN/touchdown" check "root@$OLD_AT" --ssh "ssh $KEY -p $OLD_PORT" --parts "$BIN" 2>&1 | tee -a "$R"; [ "${PIPESTATUS[0]}" = 0 ] || fail "it cannot be moved"
: > "$O/clients.txt"; for _ in $(seq 8); do python3 "$(dirname "$0")/client.py" "http://$OLD_AT:$SHOP/" "$W/none" 30 >> "$O/clients.txt" 2>> "$O/clients.err" & done; flows || fail "no orders come in"

old 'ip tuntap add dev wrong mode tun && ip link set wrong up && ip route replace 203.0.113.1/32 dev wrong' || fail "a tunnel that a program would hold"
t=$(now); S=$(timeout 100 "$BIN/touchdown" approach "root@$OLD_AT" --name wrong --ssh "ssh $KEY -p $OLD_PORT" --from "$FROM/32" --parts "$BIN" --json --open 80 < <(sleep 100) 2>&1) && bad "a way to Virtax that ends with the landing is not refused"
[[ $S == *"wrong, a tunnel that one of its programs"* && $S != *'"progress"'* ]] && ok "a way to Virtax through a tunnel that a program holds is refused after $(since "$t") s, before anything is copied" || bad "such a way is refused with other words: $S"
old 'ip route replace 203.0.113.1/32 dev road; ip link del wrong' || fail "the right way again"

FIRST=1200 approach shop --open 80 --open 22 --pause 60; PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 600) || fail "the rehearsal"; jq -r '.changes[]' <<< "$E" | sed 's/^/      changed: /' | tee -a "$R"
[ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $(jq -c .found <<< "$E")"; say "      rehearsed: up $(printf %.1f "$(of "$E" up_seconds)") s after the copy got its disk"
[ "$(troubles)" = 0 ] || say "      before the landing, $(troubles) requests failed: $(grep '^# [0-9]' "$O/clients.txt" | tail -1)"; BEFORE=$(troubles)
echo land >&3; E=$(event landed 300) || fail "the landing"; steps "$E"; V=$(event way_on 30) || fail "nobody is passed on: $(grep no_way_on "$O/events.txt")"; [ "$(of "$V" met)" = true ] || fail "the two servers do not meet: $V $(old 'ip -s link show touchdown')"; wait $T || fail "touchdown did not end well"
flows 200 || fail "nobody who comes to the old address is served: $(tail -3 "$O/clients.txt")"; IS=$(asks 5 Start); [ -n "$IS" ] && [ "$IS" != "$WAS" ] || fail "the old address is still the old server's"
ok "visitors who know only the old address are served by the new server. $(($(troubles) - BEFORE)) of their requests failed, and the longest wait was $(w=$(waited); echo "${w:-less than 1}") s"
sleep 10; LATE=$(awk '/^# [0-9]/ { print $(NF - 1) }' "$O/clients.txt" | tail -n +$((BEFORE + 1)) | sort -n | tail -1); PAUSE=$(jq .pause_ms <<< "$E"); [ "$(echo "${LATE:-0} < $PAUSE / 1000 + 1.5" | bc -l)" = 1 ] && ok "whoever had asked something when it was held was told within ${LATE:-0} s to ask again" || bad "somebody heard only after $LATE s that the old server is gone"
[ "$(asks 5 From)" = "$VISITOR" ] && ok "the new server sees who they are" || bad "the new server takes a visitor for somebody else"
sleep "${STAY:-60}"; flows || bad "a minute later nobody is served"; pkill -f test/client.py; sleep 1; judge
S=$(tm visitors "root@$OLD_AT") && [ "$(of "$S" number)" -gt 20 ] && ok "it counted $(of "$S" number) connections, $(jq --arg v "$VISITOR" '[.who[] | select(.from == $v) | .connections] | add' <<< "$S") of them ours" || bad "visitors: $S"
[ "$(old 'cat /proc/sys/kernel/random/boot_id')" = "$WAS" ] && ok "we still reach the old server by SSH" || bad "we do not reach the old server"
jq -r '.fitting // empty | map("\(.name) \(.seconds*100|round/100)") | join(", ")' <<< "$E" | sed 's/^/      fitted: /' | tee -a "$R"

say "== the old server is started again"
t=$(now); old 'systemctl reboot' 2> /dev/null; sleep 5; for _ in $(seq 90); do N=$(asks 2 Start); [ "$N" = "$IS" ] && [ "$(old 'cat /proc/sys/kernel/random/boot_id' 2> /dev/null)" != "$WAS" ] && break; sleep 1; done
NOW=$(old 'cat /proc/sys/kernel/random/boot_id'); [ "$N" = "$IS" ] && [ -n "$NOW" ] && [ "$NOW" != "$WAS" ] && ok "it is back and passes people on $(since "$t") s after it was told to" || fail "after a restart the old server passes nobody on: '$N'"

say "== the new server is lost for good, and the old one takes over again"
M=$(of "$E" machine); vx machine stop "$M" --force --wait > /dev/null; vx machine remove "$M" --disks all > /dev/null
S=$(tm settle "root@$OLD_AT" --name shop --take-back) && [ "$(of "$S" server)" = old ] || fail "taking back: $S"; [ -n "$(asks 10 Start)" ] && [ -z "$(traces)" ] && ok "it serves by itself, and nothing is left on it" || fail "it does not serve again, or something is left: $(traces)"
old 'systemctl disable -q --now wg-quick@road; rm -f /etc/wireguard/road.conf'; end

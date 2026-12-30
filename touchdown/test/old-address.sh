#!/usr/bin/env bash
# Lands a server on real Virtax whose visitors know nothing but its old address.   old-address.sh BIN_DIR OUT_DIR SYSTEM [docker]
# The server has a fixed address on a network of its own, and the visitors come from another one. They wait as long as a browser
# does, and write down each time that something went wrong. With `docker` the service and its database are containers.
SYSTEM=${3:-debian-12}; . "$(dirname "$0")/common.sh"
own_address "$SYSTEM"
old_server "$URL" virtio-blk-pci "$CARD"; [ "${4:-}" = docker ] && docker_shop || shop; clients
say "== $SYSTEM, Linux $(old uname -r)${4:+, with $4}"
asks(){ street curl -s -m "${1:-5}" -o /dev/null -D - "http://$OLD_AT/" -d '' | tr -d '\r' | sed -n "s/^X-$2: //p"; }
troubles(){ grep -c "^# [0-9]" "$O/clients.txt"; }; waited(){ grep "^# waited" "$O/clients.txt" | cut -d' ' -f3 | sort -n | tail -1; }
WAS=$(asks 5 Start); [ -n "$WAS" ] || fail "the old server does not say who it is"

LIST=$(old "$TRACKS"); approach shop --open 80 --open 22 --pause 60; PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"; jq -r '.changes[]' <<< "$E" | sed 's/^/      changed: /' | tee -a "$R"
flows || fail "nobody is served during the approach"; [ "$(troubles)" = 0 ] || fail "visitors had trouble before the landing: $(grep '^# [0-9]' "$O/clients.txt" | tail -3)"
echo land >&3; E=$(event landed 200) || fail "the landing"; steps "$E"; V=$(event way_on 30) || fail "nobody is passed on: $(grep no_way_on "$O/events.txt")"; [ "$(of "$V" met)" = true ] || fail "the two servers do not meet: $V $(old 'ip -s link show touchdown')"; wait $T || fail "touchdown did not end well"
flows 200 || fail "nobody who comes to the old address is served: $(tail -3 "$O/clients.txt")"; IS=$(asks 5 Start); [ -n "$IS" ] && [ "$IS" != "$WAS" ] || fail "the old address is still the old server's"
ok "visitors who know only the old address are served by the new server. $(troubles) of their requests failed, and the longest wait was $(w=$(waited); echo "${w:-less than 1}") s"; grep '^# [0-9]' "$O/clients.txt" | sed -E 's/^# [0-9.]+ //; s/ after.*//' | sort | uniq -c | sed 's/^/      /' | tee -a "$R"
[ "$(asks 5 From)" = $VISITOR ] && ok "the new server sees who they are" || bad "the new server takes a visitor for $(asks 5 From)"; judge; tracks "$LIST"
[ "$(old 'cat /proc/sys/kernel/random/boot_id')" = "$WAS" ] && ok "we still reach the old server by SSH" || fail "we do not reach the old server"
[ "$(street ssh $KEY root@$OLD_AT 'cat /proc/sys/kernel/random/boot_id')" = "$IS" ] && ok "others who come by SSH get to the new server, though that port was not asked for by name" || bad "SSH from elsewhere gets to $(street ssh $KEY root@$OLD_AT hostname 2>&1 | tail -1)"
S=$(tm visitors root@$OLD_AT) && [ "$(of "$S" number)" -gt 20 ] && ok "it counted $(of "$S" number) of them, the last one $(of "$S" seconds_ago) s ago" || bad "visitors: $S"
[ "$(jq -r '.who[0].from' <<< "$S")" = $VISITOR ] && [ "$(jq '.who[0].connections' <<< "$S")" -gt 20 ] && ok "and says who still comes: $(jq -c .who <<< "$S")" || bad "it does not say that $VISITOR came: $S"
[ "$(of "$S" anew)" = false ] && [ "$(of "$S" counted_for)" -lt 300 ] || bad "it does not say for how long it has counted: $S"

say "== the old server is started again, and after that the new one"
sudo pkill -9 -F "$W/old.pid"; sleep 2; sudo rm -f "$W/old.pid"; t=$(now); start_old virtio-blk-pci "$CARD"; flows 400 || fail "after a loss of power of the old server nobody is passed on"; ok "the old server lost its power and started again, and passes people on $(since "$t") s later"; [ "$(asks 5 Start)" = "$IS" ] || fail "the old server serves again itself"
S=$(tm visitors root@$OLD_AT); [ "$(of "$S" anew)" = true ] && [ "$(of "$S" counted_for)" -lt 300 ] && ok "it says that it counts anew since that start, $(of "$S" counted_for) s ago" || bad "it does not say that it counts anew: $S"
new 'systemctl reboot' 2> /dev/null; sleep 5; t=$(now); for _ in $(seq 60); do N=$(asks 2 Start); [ -n "$N" ] && [ "$N" != "$IS" ] && break; sleep 1; done; [ -n "$N" ] && [ "$N" != "$IS" ] && [ "$N" != "$WAS" ] && ok "so does the new one, and people get there again after $(since "$t") s" || fail "after a restart of the new server nobody gets there: '$N' $(new 'systemctl status --no-pager touchdown-tunnel.service' | tail -5)"
new 'systemctl try-restart systemd-networkd NetworkManager docker 2> /dev/null; true'; t=$(now); for _ in $(seq 60); do N=$(asks 1 Start); [ -n "$N" ] && break; sleep .2; done
[ -n "$N" ] && [ "$(new 'ip rule | grep -c "lookup local"')" = 2 ] && ok "and after its network was set up again in the middle of it all, $(since "$t") s later" || bad "$(since "$t") s after a restart of its network nobody gets there: $(new 'ip rule; ip route show table 17462; ip route; ip address; grep . /proc/sys/net/ipv4/conf/*/{rp_filter,accept_local}; wg show 2> /dev/null; nft list ruleset 2> /dev/null; iptables-save 2> /dev/null; journalctl -b --no-pager -u systemd-networkd -u touchdown-tunnel | tail -n 40')"

say "== the new server is lost for good, and the old one takes over again"
M=$(of "$E" machine); vx machine stop "$M" --force --wait > /dev/null; vx machine remove "$M" --disks all > /dev/null
S=$(tm settle root@$OLD_AT --name shop --take-back) && [ "$(of "$S" server)" = old ] || fail "taking back: $S"; [ -n "$(asks 10 Start)" ] && [ -z "$(traces)" ] && ok "it serves by itself, and nothing is left on it" || fail "it does not serve again, or something is left: $(traces)"
end

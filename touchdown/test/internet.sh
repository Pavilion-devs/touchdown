#!/usr/bin/env bash
# Lands a server that a hosting company runs somewhere else, over the real internet.   internet.sh BIN_DIR OUT_DIR PLACE
# What PLACE is, and how that server reaches Virtax, says road() in common.sh. It takes orders on port 80, as shop() there sets it up.
. "$(dirname "$0")/common.sh"; road "$3"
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

#!/usr/bin/env bash
# `touchdown settle` right after a landing whose touchdown was killed, while Virtax still writes what that one had asked for: that
# the new machine is the server now. On a slow disk this takes half a second.   settle.sh BIN_DIR OUT_DIR
. "$(dirname "$0")/common.sh"
H=$(cd "$(dirname "$0")" && pwd)
old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 virtio-blk-pci "user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22,hostfwd=tcp:203.0.113.2:80-:80"
shop; clients
LINE="python3 $H/cut.py $W/cut ssh"; approach shop --open 80 --open 22 --pause 40; LINE=; echo "http://$(at 80)/" > "$W/new-url"; PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"
echo land >&3; for _ in $(seq 4000); do [ -e "$W/cut" ] && break; sleep .05; done; sleep 1; kill -9 $T; rm -f "$W/cut"
fenced(){ [ "$(old '[ -e /etc/touchdown-fence/committed ] && echo fenced')" = fenced ]; }; fenced || fail "the old server is not fenced for good"
M=$(vx machine list --label touchdown-landing=shop --json | jq -r '.. | .id? // empty'); [ -n "$M" ] || fail "there is no new machine: $(vx machine list)"
# While `settle` asks the old server, the new machine gets the mark that the killed one had asked for.
printf '#!/bin/bash\nvx machine update %s --label touchdown-server=shop > /dev/null; exec ssh "$@"\n' "$M" > "$W/late"; chmod +x "$W/late"
late(){ "$BIN/touchdown" settle "root@$OLD_AT" --name shop --ssh "$W/late $KEY -p $OLD_PORT" --parts "$BIN" --json "$@"; }

late > "$O/settle.txt" 2>&1; S=$(grep '"settled"' "$O/settle.txt"); [ "$(of "${S:-{\}}" server)" = new ] && ok "settle sees that the new machine became the server while it asked the old one" || bad "settle: $(cat "$O/settle.txt")"
vx machine update "$M" --label touchdown=shop --label touchdown-landing=shop > /dev/null
late --take-back > "$O/take-back.txt" 2>&1 && bad "the old server was taken back, and the new one is marked as the server: $(cat "$O/take-back.txt")"
fenced && ok "nor is the old one taken back at that moment: $(grep -oE 'the new server[^"]*' "$O/take-back.txt" | head -1)" || bad "the old server serves again, beside the new one"
# Now it gets that mark while --take-back stops it to remove it, as if the touchdown that landed it still went on. Marked before the
# last look at it, it is started again and serves. Marked after that it has served nobody, is removed, and the old one serves.
if [ -z "$BAD" ]; then
  vx machine update "$M" --label touchdown=shop --label touchdown-landing=shop > /dev/null
  (for _ in $(seq 4000); do [ "$(vx machine get "$M" --json | jq -r .wanted)" = running ] || break; done; vx machine update "$M" --label touchdown-server=shop > "$O/marked.txt" 2>&1) & MARK=$!
  tm settle "root@$OLD_AT" --name shop --take-back > "$O/both.txt" 2>&1; wait $MARK; IS=$(vx machine list --label touchdown-server=shop | grep "$M")
  if [ -n "$IS" ]; then grep -q "opened meanwhile" "$O/both.txt" && grep -q running <<< "$IS" && fenced && ok "nor while the new one is being stopped to be removed: it is started again, and serves" || bad "marked while it was stopped: $IS $(cat "$O/both.txt" "$O/marked.txt")"
  else grep -q "Phase: *stopped" "$O/marked.txt" && grep -q '"server":"old"' "$O/both.txt" && ! fenced && ok "marked just after it was stopped for good, it is removed, and only the old one serves" || bad "it was marked in time, or nobody serves: $(cat "$O/both.txt" "$O/marked.txt")"; end; exit; fi
fi
if [ -z "$BAD" ]; then
  flows 200 || fail "nobody is served"; judge; [ "$(left shop)" = 0 ] && ok "and nothing of the landing is left on Virtax" || bad "$(left shop) things are left"
  vx machine stop "$M" --force --wait > /dev/null; vx machine remove "$M" --disks all > /dev/null
  S=$(tm settle "root@$OLD_AT" --name shop --take-back) && [ "$(of "$S" server)" = old ] && [ -z "$(traces)" ] && ok "once that one is gone, --take-back has the old one serve again" || bad "taking back: $S"
fi
end

#!/usr/bin/env bash
# Lands on real Virtax while things go wrong.   go-around.sh BIN_DIR OUT_DIR
# Clients order from the outside all the time. Whatever breaks, one of the two servers has to serve them in the end, never both,
# and no order that was confirmed may be missing there.
. "$(dirname "$0")/common.sh"
H=$(cd "$(dirname "$0")" && pwd)
old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 virtio-blk-pci "user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22,hostfwd=tcp:203.0.113.2:80-:80"
shop; clients; W0=0
went(){ # seconds words: it goes around, for this reason
  W0=$((W0 + 1)); E=$(event went_around "$1" $W0) || fail "it should go around: $2"; grep -q "$2" <<< "$E" || fail "it went around for another reason: $E"; }
unharmed(){ flows 100 || fail "$1: the old server serves nobody"; [ -z "$(traces)" ] || fail "$1: something is left on the old server: $(traces)"
  [ "$(vx machine list --label touchdown-landing=shop --json | jq '[.. | .id? // empty] | length')" = 0 ] || fail "$1: the new machine is still there"; }

approach shop --open 80 --open 22 --pause 40 --check '[ ! -e /root/broken ]' --before '[ ! -e /root/unable ] || { echo the database is away >&2; false; }'; echo "http://$(at 80)/" > "$W/new-url"
echo land >&3; went 20 'needs a rehearsal that passed'; ok "it does not land without a rehearsal"
old 'touch /root/unable'; echo rehearse >&3; E=$(event rehearsed 60) || fail "the rehearsal"; [ "$(of "$E" passed)" = false ] && grep -q 'the database is away' <<< "$E" || fail "it should not be able to: $E"; old 'rm /root/unable'; unharmed "a command that fails"; ok "no copy is made when the command that is to run before it fails"
echo rehearse >&3; E=$(event rehearsed 500 2) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"; say "      rehearsed: up $(of "$E" up_seconds | xargs printf %.1f) s after the copy got its disk"
old 'systemd-run -q --unit=extra python3 -m http.server 3001; sleep 1'; echo land >&3; went 60 'has changed since the rehearsal'; old 'systemctl stop extra'; unharmed "a changed server"; ok "nor when the old server has changed since: $(of "$E" why | cut -d: -f3-)"

old 'touch /root/unable'; echo land >&3; went 60 'the database is away'; echo before >&3; unharmed "a command that fails in the landing"; ok "nor when that command fails in the landing. From here on it would still fail, and is not run any more"
old 'touch /root/broken; sync'; echo land >&3; went 150 'lacks something that it had in the rehearsal'; unharmed "a new server that lacks something"; ok "the new server lacks something in the last moment, and the old one goes on: $(of "$E" why | cut -c1-150)"
old 'rm /root/broken'; echo land >&3; event holding 150 2 > /dev/null || fail "the landing"; echo around >&3; t=$(now); went 60 'told to go around'; flows || fail "nobody is served"; ok "told to go around while the old server is held: people are served again after $(since "$t") s"; unharmed "told to go around"

say "== the receiver cannot be reached any more in the middle of a landing"
# The machine that the old server runs in goes on answering for it, as a proxy would.
RX=$(grep -o '"receiver":"[^"]*"' "$O/events.txt" | head -1 | grep -o '[0-9]*"$' | tr -d '"'); line(){ in_world iptables "$1" OUTPUT -d 203.0.113.1 -p tcp --dport "$RX" -j DROP; }
echo land >&3; event waiting 150 4 > /dev/null || fail "the landing"; line -I; t=$(now); went 60 'no way to the receiver'; took=$(since "$t"); flows || fail "nobody is served"; line -D
[ "${took%.*}" -lt 30 ] && ok "it goes around ${took} s later, and the old server serves" || bad "it took $took s to go around"
event link_back 60 > /dev/null && ok "the copy is not lost: the old server reaches the receiver again $(since "$t") s after the line broke" || fail "the receiver is not found again"

say "== touchdown is killed while the old server is held"
echo land >&3; event holding 150 3 > /dev/null || fail "the landing"; kill -9 $T; t=$(now); flows 200 || fail "nobody is served"; ok "the old server goes on by itself, and people are served again after $(since "$t") s"
[ "$(vx machine list --label touchdown-landing=shop --json | jq '[.. | .id? // empty] | length')" = 1 ] || fail "there should be a new machine left"
"$BIN/touchdown" abort shop > "$O/abort.txt" 2>&1 && fail "abort should not throw away what may be the only server"; grep -q settle "$O/abort.txt" || fail "abort: $(cat "$O/abort.txt")"
S=$(tm settle root@203.0.113.2 --name shop) || fail "settle: $S"; [ "$(of "$S" server)" = old ] && [ "$(left shop)" = 0 ] && unharmed "settled" && ok "settle finds out that nothing was committed, and removes $(of "$S" things) things from Virtax" || fail "settle: $S"

say "== the line breaks just when the old server is told that it is over"
LINE="python3 $H/cut.py $W/cut ssh"; approach store --open 80 --open 22; echo "http://$(at 80)/" > "$W/new-url"; PORT=$(at 22); PORT=${PORT##*:}
sudo pkill -f test/client.py; mv "$O/clients.txt" "$O/clients-shop.txt"; clients; echo "http://$(at 80)/" > "$W/new-url"
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"
echo land >&3; E=$(event landed 200) || fail "the landing"; U=$(event unheard 1) || fail "the line did not break"; steps "$E"; wait $T || fail "touchdown did not end well"
flows 200 || fail "nobody is served"; ok "nobody heard the old server's answer ($(of "$U" why)), it was asked again, and the new one serves"; judge
[ "$(old '[ -e /etc/touchdown-fence/committed ] && echo fenced')" = fenced ] || fail "the old server is not fenced for good"
S=$(tm settle root@203.0.113.2 --name store | grep settled) && [ "$(of "$S" server)" = new ] && [ "$(left store)" = 0 ] && flows && ok "settle after that changes nothing" || fail "settle: $S"
tm settle root@203.0.113.2 --name store --take-back > "$O/take-back.txt" 2>&1 && fail "the old server was taken back while the new one serves"
for more in "" --take-back; do tm settle root@203.0.113.2 --name other $more > "$O/other.txt" 2>&1 && fail "settle under another name does something"; grep -q "name store" "$O/other.txt" || fail "settle under another name: $(cat "$O/other.txt")"; done
flows && ok "settle under the name of another move changes nothing, and says which move closed the old server"; judge

say "== the new server is lost for good, and the old one takes over again"
M=$(vx machine list --label touchdown-server=store --json | jq -r '.. | .id? // empty'); vx machine stop "$M" --force --wait > /dev/null; vx machine remove "$M" --disks all > /dev/null; rm "$W/new-url"
tm settle root@203.0.113.2 --name store > "$O/settle.txt" 2>&1 && fail "the old server should not take over by itself"; grep -q take-back "$O/settle.txt" || fail "settle: $(cat "$O/settle.txt")"
S=$(tm settle root@203.0.113.2 --name store --take-back) && [ "$(of "$S" server)" = old ] || fail "taking back: $S"; sudo pkill -f test/client.py; clients; unharmed "taken back"; ok "it does not do so unasked, and with --take-back it serves as before"

[ "$(vx port list --label touchdown-server=store --json | jq '[.. | .id? // empty] | length')" = 0 ] && ok "and its public ports are given back" || bad "it still has public ports: $(vx port list)"

say "== the agent on the old server is killed just after that one was closed for good, and before it leads anybody on"
LINE=; approach fourth --open 80 --open 22; PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"
old 'until [ -e /etc/touchdown-fence/committed ]; do sleep .01; done; pkill -9 -f "^/proc/self/fd/9 copy" && echo killed' > "$O/agent.txt" 2>&1 & KILLER=$!; WAS=$(old 'cat /proc/sys/kernel/random/boot_id')
echo land >&3; E=$(event landed 200) || fail "the landing"; steps "$E"; V=$(event way_on 60) || fail "nobody is led on: $(tail -3 "$O/events.txt")"; wait $T || fail "touchdown did not end well"; wait $KILLER; grep -q killed "$O/agent.txt" || fail "the agent was not killed: $(cat "$O/agent.txt")"
IS=; for _ in $(seq 40); do IS=$(in_world curl -s -m 2 -o /dev/null -D - "http://$OLD_AT/" -d '' | tr -d '\r' | sed -n 's/^X-Start: //p'); [ -n "$IS" ] && break; sleep .5; done
[ -n "$IS" ] && [ "$IS" != "$WAS" ] && [ "$(of "$V" met)" = true ] && ok "Touchdown starts another, and who comes to the old address is served by the new server" || fail "the old address leads to '$IS': $V"
M=$(vx machine list --label touchdown-server=fourth --json | jq -r '.. | .id? // empty'); vx machine stop "$M" --force --wait > /dev/null; vx machine remove "$M" --disks all > /dev/null; tm settle root@203.0.113.2 --name fourth --take-back > "$O/take-back.txt" 2>&1 || fail "taking back: $(cat "$O/take-back.txt")"

say "== the old server is told, and touchdown is killed before it lets anybody to the new one"
rm -f "$W/cut"; LINE="python3 $H/cut.py $W/cut ssh"; approach fifth --open 80 --open 22; LINE=
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"
echo land >&3; for _ in $(seq 4000); do [ -e "$W/cut" ] && break; sleep .05; done; sleep 1; kill -9 $T; [ "$(old '[ -e /etc/touchdown-fence/committed ] && echo fenced')" = fenced ] || fail "the old server is not fenced for good"
S=$(tm settle root@203.0.113.2 --name fifth --take-back | grep settled) && [ "$(of "$S" server)" = old ] && [ "$(left fifth)" = 0 ] || fail "taking back: $S"; sudo pkill -f test/client.py; clients; unharmed "taken back at once"
ok "with --take-back the old server serves again, and the new one, which nobody had reached, is gone"

say "== told to stop in the middle of a rehearsal"
approach third; echo rehearse >&3; event rehearsing 120 > /dev/null || fail "the rehearsal"; sleep 12; t=$(now); echo stop >&3; wait $T || fail "touchdown did not end well"
[ "$(left third)" = 0 ] && ok "all is gone from Virtax $(since "$t") s later" || fail "$(left third) things are left: $(vx machine list; vx disk list; vx network list)"; unharmed "stopped"
end

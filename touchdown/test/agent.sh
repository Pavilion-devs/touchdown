#!/usr/bin/env bash
# Moves a server to real Virtax the way that a coding agent does it, by `touchdown mcp`. Each call comes from an agent of its own that is
# killed after it, so nothing depends on one that stays. Also tries to land without a person.   agent.sh BIN_DIR OUT_DIR SYSTEM
SYSTEM=${3:-debian-12}; . "$(dirname "$0")/common.sh"
own_address "$SYSTEM"; old_server "$URL" virtio-blk-pci "$CARD"; shop; clients
old 'printf "[Service]\nExecStart=/bin/sleep 1000000\n[Install]\nWantedBy=multi-user.target\n" > /etc/systemd/system/reports.service; systemctl daemon-reload; systemctl start reports.service'
mkdir -p ~/.ssh; printf 'Host old-server\n  HostName %s\n  User root\n  IdentityFile %s\n  StrictHostKeyChecking no\n  UserKnownHostsFile /dev/null\n  LogLevel ERROR\n' "$OLD_AT" "$W/key" > ~/.ssh/config; chmod 600 ~/.ssh/config
export PATH=$BIN:$PATH; HERE=$(cd "$(dirname "$0")" && pwd); TOLD=$O/agent.txt; : > "$TOLD"; rm -rf ~/.local/state/touchdown; ONE='{"name": "shop"}'
agent(){ local said end; echo "> $*" >> "$TOLD"; said=$(python3 "$HERE/agent.py" "$@" 2>&1); end=$?; echo "$said" | tee -a "$TOLD"; return $end; }
does(){ local want=$1 said; shift; said=$(agent "$@") && grep -q "$want" <<< "$said" || { echo "$said"; fail "$3 does not say: $want"; }; }
refuses(){ local want=$1 said; shift; if said=$(agent "$@"); then echo "$said"; fail "$3 was done"; fi; grep -q "$want" <<< "$said" || { echo "$said"; fail "$3 is refused, but does not say: $want"; }; }
until_said(){ local said; for _ in 1 2 3 4 5 6 7 8 9 10; do said=$(agent "$1" nobody wait "$ONE"); grep -q "$2" <<< "$said" && return; done; echo "$said"; fail "it never says: $2"; }
landings(){ grep -c '"event":"ordered","order":"land"' ~/.local/state/touchdown/shop/events; }
approaches(){ agent "$1" nobody approach '{"server": "old-server", "name": "shop", "open": ["80"]}' > /dev/null || fail "approach"; until_said "$1" 'kept up to date'; }

does 'can be moved while it runs' newest nobody check '{"server": "old-server"}'
approaches newest; does 'shop, from old-server: The copy is kept up to date' handshake nobody moves
refuses 'still going on' newest nobody approach '{"server": "old-server", "name": "shop"}'
refuses 'needs a rehearsal that passed' newest yes land "$ONE"
agent newest nobody rehearse "$ONE" > /dev/null; until_said newest 'reports.service was started by hand'
refuses 'needs a rehearsal that passed' newest yes land "$ONE"
does 'before it starts' newest nobody fix '{"name": "shop", "command": "systemctl enable reports.service"}'
refuses 'one line' newest nobody fix '{"name": "shop", "command": "true\nland"}'
agent handshake nobody rehearse "$ONE" > /dev/null; until_said handshake 'it can land'
ok "an agent that is gone after every call finds its move again, and gets to a rehearsal that passed"

for era in newest handshake; do
  refuses 'touchdown tell shop land' $era nobody land "$ONE"; refuses 'did not allow it' $era no land "$ONE"; refuses 'typed something else' $era other land "$ONE"
done
# On a phone the person sees the chat and no form. They send the name, and Claude Code tells us of each message that they send.
by_phone(){ local CLAUDE_CODE_ENVIRONMENT_KIND=bridge; export CLAUDE_CODE_ENVIRONMENT_KIND; "$@"; }
# What the agent said to them is in a file, as Claude Code writes it. Here it shows them what touchdown says, or less than that.
sends(){
  [ -z "${2:-}" ] || jq -nc --arg text "$2" '{type: "assistant", message: {content: [{type: "text", $text}]}}' >> "$W/session"
  jq -nc --arg prompt "$1" --arg path "$W/session" '{$prompt, transcript_path: $path, session_id: "one"}' | touchdown heard; jq -nc --arg content "$1" '{type: "user", message: {$content}}' >> "$W/session"
}
shows(){ by_phone agent newest nobody land "$ONE" || true; }
by_phone refuses 'touchdown tell shop land' newest yes land "$ONE"; [ -z "$(sends 'land it')" ] || fail "a message before any question counts"
for word in 'yes, land it' another; do by_phone refuses 'next message: shop' newest yes land "$ONE"; sends "$word" "$(shows)" | grep -q 'allows nothing' && [ -z "$(sends shop)" ] || fail "'$word' allows a landing, or a name that is sent after it"; done
by_phone refuses 'next message: shop' newest nobody land "$ONE"; sends shop 'May I land shop?' | grep -q 'does not count yet' || fail "the name counts for a question that was only shown before"; by_phone refuses 'next message: shop' newest nobody land "$ONE"
touchdown tell shop land < /dev/null > "$W/none" 2>&1 && fail "it lands for somebody who is at no terminal"; grep -q 'at a terminal' "$W/none" || fail "it is refused for another reason: $(cat "$W/none")"
[ "$(landings)" = 0 ] || fail "it was told to land, and nobody had allowed that"
for order in ' land' 'land ' $'land\t'; do script -qec "touchdown tell shop '$order'" /dev/null <<< no >> "$TOLD" 2>&1; done
# While the person thinks, a fix comes and a rehearsal passes with it. So it could land, but they have not been told of that fix.
export GO=$W/go; agent newest late land "$ONE" > "$W/late" & L=$!; sleep 3; agent newest nobody fix '{"name": "shop", "command": "true"}' > /dev/null; agent newest nobody rehearse "$ONE" > /dev/null; until_said newest 'it can land'
touch "$GO"; wait $L; [ "$(grep -c '^? Land shop' "$W/late")" = 2 ] && grep -q 'Changed on the copy by: true' "$W/late" && grep -q 'did not allow it' "$W/late" || { cat "$W/late"; fail "the person is not asked again after a fix"; }
[ "$(landings)" = 0 ] || fail "it lands with a fix that the person was not told of"
ok "it does not land without a person: not when nobody can be asked, nor after a no, another name, or a change behind the question"

agent handshake yes land "$ONE" > "$W/land" & L=$!; for _ in $(seq 400); do grep -q '"holding"' ~/.local/state/touchdown/shop/events && break; sleep .1; done
does 'went around' newest nobody around "$ONE"; wait $L; flows || fail "nobody is served after going around"
grep -q 'Changed on the copy by: systemctl enable reports.service' "$W/land" || { cat "$W/land"; fail "the person is not told what was changed"; }
ok "a landing that the agent began is called off by another one"

sleep 3; agent newest yes land "$ONE" > "$W/land" & L=$!; for _ in $(seq 400); do [ "$(grep -c '"holding"' ~/.local/state/touchdown/shop/events)" = 2 ] && break; sleep .1; done; sleep .3
pkill -9 -f 'touchdown approach'; wait $L; flows || fail "nobody is served after touchdown was killed"; sleep 5
agent newest nobody wait "$ONE" | grep -q 'middle of a landing' || fail "it does not say that a landing was cut off"
refuses "touchdown settle 'old-server' --name shop" newest nobody settle '{"server": "old-server", "name": "shop"}'
does 'The old server serves' newest yes settle '{"server": "old-server", "name": "shop"}'
ok "a landing in the middle of which touchdown was killed is settled, once a person says so"

approaches handshake; agent newest nobody fix '{"name": "shop", "command": "systemctl enable reports.service"}' > /dev/null; agent newest nobody rehearse "$ONE" > /dev/null; until_said newest 'it can land'
by_phone refuses 'next message: shop' newest nobody land "$ONE"; sends 'Shop' "$(shows)" | grep -q 'Call the same tool again' || fail "the name does not allow it"
WHEN=$(served); by_phone agent newest nobody land "$ONE" > "$W/land" || { cat "$W/land"; fail "it does not land"; }; until_said newest 'It has landed: the new server serves\.$'
for _ in $(seq 200); do [ "$(served)" -gt $((WHEN + 200)) ] && break; sleep .1; done; does '^[1-9][0-9]* connections' newest nobody visitors '{"server": "old-server"}'
sudo pkill -f test/client.py; sleep 1; new(){ street ssh $KEY "root@$OLD_AT" "$@"; }; judge
cat "$TOLD" >> "$R"; ok "an agent moves a server, with one word that a person sends it from a phone"; end

#!/usr/bin/env bash
# Moves a server to real Virtax the way that a person does it, and keeps every line that they see and when.   words.sh BIN_DIR OUT_DIR SYSTEM
# Somebody started a program on the server by hand, which the rehearsal has to find. What is kept is in the README and on the site:
# words.txt has a line for each, with the seconds since the first command, and then `$` for a command, `>` for an order, `|` for an answer.
# Before that, the same landing is called off, and then broken by killing touchdown, which is in broken.txt. began.txt says when each of both
# began, by the clock of clients.txt.
SYSTEM=${3:-debian-12}; . "$(dirname "$0")/common.sh"
own_address "$SYSTEM"; old_server "$URL" virtio-blk-pci "$CARD"; shop; clients
old 'printf "[Service]\nExecStart=/bin/sleep 1000000\n[Install]\nWantedBy=multi-user.target\n" > /etc/systemd/system/reports.service; systemctl daemon-reload; systemctl start reports.service'
# The name for the server that a person has in their own configuration, and the command in their path.
mkdir -p ~/.ssh; printf 'Host old-server\n  HostName %s\n  User root\n  IdentityFile %s\n  StrictHostKeyChecking no\n  UserKnownHostsFile /dev/null\n  LogLevel ERROR\n' "$OLD_AT" "$W/key" > ~/.ssh/config; chmod 600 ~/.ssh/config
export PATH=$BIN:$PATH; mkfifo "$W/orders"
begin(){ TOLD=$O/$1.txt; BEGAN=$(now); : > "$TOLD"; echo "$1 $BEGAN" >> "$O/began.txt"; }
keep(){ local line; while IFS= read -r line; do echo "$(echo "$(now) - $BEGAN" | bc | xargs printf %.2f) $1 $line" >> "$TOLD"; done; }
run(){ keep '$' <<< "$*"; "$@" 2>&1 | keep '|'; return "${PIPESTATUS[0]}"; }
order(){ keep '>' <<< "$*"; echo "$*" >&3; }
told(){ # words seconds [count]: waits until that was said so often
  for _ in $(seq $(($2 * 10))); do [ "$(grep -c "| .*$1" "$TOLD")" -ge "${3:-1}" ] && return; grep -q '| failed: ' "$TOLD" && break; sleep .1; done; tail -n 12 "$TOLD"; fail "it does not say: $1"; }
approaches(){ run touchdown approach old-server --name shop --open 80 "$@" < "$W/orders" & T=$!; exec 3> "$W/orders"; told 'first round done' 400; }

: > "$O/began.txt"; begin broken; approaches; order fix systemctl enable reports.service; order rehearse; told 'rehearsal passed' 400
order land; told 'the old server is held' 200; sleep .3; order around; told 'went around' 60; flows || fail "nobody is served after going around"
sleep 6; order land; told 'the old server is held' 200 2; sleep .3; keep '!' <<< "touchdown is killed"; pkill -9 -x touchdown; flows || fail "nobody is served after touchdown was killed"
exec 3>&-; wait $T; sleep 5; run touchdown settle old-server --name shop || fail "touchdown settle"; told 'the landing was called off' 1

begin words; run touchdown check old-server || { cat "$TOLD"; fail "touchdown check"; }
approaches; order rehearse; told 'rehearsal failed' 400; told 'reports.service was started by hand' 1
order fix systemctl enable reports.service; order rehearse; told 'rehearsal passed' 400; WHEN=$(served)
order land; told 'landed: ' 200; told 'who still comes to the old address is passed on' 30; wait $T || fail "touchdown did not end well"
for _ in $(seq 200); do [ "$(served)" -gt $((WHEN + 200)) ] && break; sleep .1; done; run touchdown visitors old-server || fail "touchdown visitors"; told 'connections' 1
sudo pkill -f test/client.py; sleep 1; new(){ street ssh $KEY "root@$OLD_AT" "$@"; }; judge # who comes by SSH from elsewhere gets to the new server, too
cat "$O/broken.txt" "$O/words.txt" >> "$R"; ok "a person reads all they need: what it lacks, how to put that right, and how it ended"; end

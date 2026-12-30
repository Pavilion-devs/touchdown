# Part of live-server.sh: whatever breaks in the middle of a landing, the old server either serves as before or not at all.
# It has a web server besides the orders, and those come in by SSH from here, which is what a fence lets through.
say "== the fence"
old 'printf "[Service]\nExecStart=/usr/bin/python3 -m http.server 8000 --directory /srv\n[Install]\nWantedBy=multi-user.target\n" > /etc/systemd/system/web.service; systemctl enable -q --now web.service; sync' || fail "a web server"
web(){ [ "$(curl -s -o /dev/null -w '%{http_code}' -m 2 http://127.0.0.1:3222/)" = 200 ]; }
soon(){ for _ in $(seq 100); do "$@" && return 0; sleep .1; done; return 1; }
traces(){ old 'ls -d /sys/fs/bpf/touchdown /etc/touchdown-fence /etc/systemd/system/touchdown-fence.service /etc/systemd/system/sysinit.target.wants/touchdown-fence.service 2>/dev/null; true'; }
free(){ soon web || fail "$1: nobody reaches the server"; [ -z "$(traces)" ] || fail "$1: something of the fence is left: $(traces)"; }
fenced(){ web && fail "$1: the server serves"; old true || fail "$1: we cannot reach the server either"; }
settle(){ local s; s=$(old "/root/touchdown-agent settle $*") || fail "settle: $s"; of "$s" how; }
again(){ # stop it, the way that the words say, and start it again
  "$@"; while kill -0 "$(cat "$W/old.pid" 2>/dev/null)" 2>/dev/null; do sleep .1; done; rm -f "$W/old.pid"; server old "$W/old.raw" 2222 || fail "the old server did not start again"; }
knock(){ exec 5<> /dev/tcp/127.0.0.1/3222; sleep .2; }; ask(){ printf 'GET / HTTP/1.0\r\n\r\n' >&5; }; answered(){ local a; read -r -t "$1" a <&5; [[ $a == *200* ]]; }
power(){ kill -9 "$(cat "$W/old.pid")"; }; shutdown(){ old 'systemctl poweroff' 2>/dev/null; for _ in $(seq 300); do kill -0 "$(cat "$W/old.pid" 2>/dev/null)" 2>/dev/null || return; sleep .1; done; power; }
soon web || fail "the web server"
if [ -z "$ONLY" ]; then

echo 'leave 3' >&3; event landed 60 2 > /dev/null || fail "leaving"; [ "$(traces | wc -l)" = 4 ] || fail "the fence is not in place: $(traces)"
sleep 4; echo commit >&3; C=$(event thawed 10 2) || fail "no answer to a late commit"
[ "$(of "$C" held)" = False ] && free "too late" && moving && ok "a commit that comes after the server was let go is refused, and it serves as before" || fail "too late: $C"

P=$(old 'pgrep -f "[/]root/touchdown-agent copy"'); mkfifo "$W/kill"; $SSH -p 2222 root@127.0.0.1 "read -r x; kill -9 $(echo $P)" < "$W/kill" & exec 4> "$W/kill"; sleep 1
knock; echo 'leave 60' >&3; event landed 60 3 > /dev/null || fail "leaving"; sleep .3; moving && fail "orders came in while the server was held"
ask; web && fail "the server answers while it is held, and what it says then is lost"; answered 1 && fail "a connection from before gets answers while the server is held"
echo now >&4; moving || fail "the server stands still after the agent was killed"; answered 10 || fail "what was asked in the middle got no answer afterwards"; exec 4>&- 5>&-; sleep 1; free "killed"
ok "nobody gets an answer while the server is held. The agent is killed: the server goes on at once, and answers what it was asked in the middle"

fi; if [ -z "$ONLY" ] || [ "$ONLY" = early ]; then

# Between putting up the fence and writing it down for the next start there is a moment. What the agent writes after it would close the
# server at its next start, though it was called off.
waits(){ old 'for p in $(pgrep touchdown); do echo "== $p $(tr "\\0" " " < /proc/$p/cmdline)"; for t in /proc/$p/task/*; do echo "$(cat $t/wchan) $(cat $t/syscall)"; cat $t/stack; done; done; cat /proc/locks; ls -l /sys/fs/bpf/touchdown /etc/touchdown-fence' > "$O/waits.txt" 2>&1; }
over(){ [ "$(grep -c '"event":"thawed"' "$O/events.txt")" -gt "$1" ] || grep -q '"event":"failed"' "$O/events.txt"; }
agent; for late in 0 .01 .02 .04 .08 .16; do THAWED=$(grep -c '"event":"thawed"' "$O/events.txt")
  old "until [ -e /sys/fs/bpf/touchdown/fence_in ]; do :; done; sleep $late; /root/touchdown-agent settle" > "$W/early" & EARLY=$!; sleep .5; echo 'leave 1' >&3
  wait $EARLY; grep -q stays "$W/early" || fail "asked early: $(cat "$W/early")"; soon over "$THAWED" || { waits; for _ in 1 2 3 4 5; do soon over "$THAWED" && break; done; over "$THAWED" && say "      it took more than 10 s once until the agent said so" || fail "asked early: the agent does not end the landing"; }; free "asked $late s after the fence went up"
  ! grep -q '"event":"failed"' "$O/events.txt" || agent
done; moving && ok "asked 6 times how it ended, up to 0.16 s after the fence went up: the server serves each time, and nothing is left for its next start" || fail "asked early: the server stands still"

# Whoever puts up a fence or takes one away does so alone. Else one who found none, and cleans up, could take away that of a server
# which has moved in the meantime.
N=$(grep -c '"event":"landed"' "$O/events.txt"); old 'flock /run/touchdown-fence.lock sh -c "echo held; sleep 4"' > "$W/turn" & soon grep -q held "$W/turn" || fail "nobody else gets to the fence"; echo 'leave 9' >&3; sleep 2; [ -z "$(traces)" ] || fail "a landing did not wait for its turn: $(traces)"
# After a first round the receiver reads the whole copy back, before the server is held. Some of GitHub's machines need more than 10 s.
event landed 60 $((N + 1)) > /dev/null || { waits; fail "a landing that had to wait for its turn did not go on: $(cat "$O/waits.txt")"; }; echo thaw >&3; event thawed 10 > /dev/null || fail "a landing that had to wait for its turn was not called off"; soon moving; free "after a wait"
ok "a landing waits while somebody else is at the fence, and then goes on"

# Two landings of one server, which is a mistake, but must not end in two servers either. The other one's agent copies to another file.
other(){ KEY=$(od -An -N32 -tx1 /dev/urandom | tr -d " \n"); "$BIN/touchdown-receiver" 127.0.0.1:9001 <<< $KEY 2> /dev/null & RECEIVER2=$!; rm -f "$W/orders2" "$W/other.raw"; mkfifo "$W/orders2"; truncate -s 5G "$W/other.raw"; : > "$O/other.txt"; sleep 1
  $SSH -p 2222 root@127.0.0.1 "/root/touchdown-agent copy / --to 10.0.2.2:9001 --disk $W/other.raw" < "$W/orders2" > "$O/other.txt" 2>&1 & OTHER=$!; exec 7> "$W/orders2"; echo $KEY >&7
  for _ in $(seq 400); do grep -q '"event":"copied"' "$O/other.txt" && return; sleep .5; done; fail "the other agent: $(tail -3 "$O/other.txt")"; }
gone(){ exec 7>&-; kill $RECEIVER2 $OTHER 2> /dev/null; wait $RECEIVER2 $OTHER 2> /dev/null; rm -f "$W/other.raw"; }
agent; other; X=$(old 'pgrep -f "[/]root/touchdown-agent copy.*:9001"' | tr '\n' ' ')
# Ready before the server is held, as nobody can come in by a new program then.
mkfifo "$W/kill2"; $SSH -p 2222 root@127.0.0.1 "read -r x; kill -9 $X; sleep 1; echo done" < "$W/kill2" > "$W/killed" & exec 4> "$W/kill2"; sleep 1
echo 'leave 60' >&3; event landed 60 > /dev/null || fail "two landings: leaving"; echo now >&4; sleep 3; exec 4>&-; web && fail "two landings: the end of the other one took the fence away"
echo commit >&3; event fenced 10 > /dev/null || fail "two landings: the first cannot commit any more: $(tail -2 "$O/events.txt")"; event left 20 > /dev/null; echo opened >&3
fenced "two landings"; [ "$(settle)" = moved ] || fail "two landings: it forgot that it moved"; gone; [ "$(settle alone)" = stays ] && free "two landings"
soon moving && ok "two landings of one server at once: the agent of the other one is killed, and that changes nothing for the one that put up the fence" || fail "two landings: the server stands still"

agent; other; echo 'leave 60 one' >&3; echo 'leave 60 two' >&7; FIRST=; for _ in $(seq 120); do grep -q '"event":"landed"' "$O/events.txt" && { FIRST=one; break; }; grep -q '"event":"landed"' "$O/other.txt" && { FIRST=two; break; }; sleep .5; done
case $FIRST in one) SAID=$O/events.txt; LATER=$O/other.txt;; two) SAID=$O/other.txt; LATER=$O/events.txt;; *) fail "two landings at the same moment: none lands";; esac
for _ in $(seq 20); do grep -q '"event":"thawed"' "$LATER" && break; sleep .5; done; grep '"event":"thawed"' "$LATER" | grep -q "from another landing" || fail "two landings at the same moment: the second one says $(tail -2 "$LATER")"
if [ $FIRST = one ]; then echo commit >&3; else echo commit >&7; fi; for _ in $(seq 20); do grep -q '"event":"left"' "$SAID" && break; sleep .5; done
fenced "two landings at the same moment"; S=$(old '/root/touchdown-agent settle'); [ "$(of "$S" how)" = moved ] && [[ $(of "$S" of) == *" $FIRST" ]] || fail "two landings at the same moment: $FIRST was committed, and it says $S"
gone; [ "$(settle alone)" = stays ] && free "two landings at the same moment"; soon moving && ok "both told to land at the same moment: one does ($FIRST), the other one finds that out, and the server remembers which it was" || fail "two landings at the same moment: the server stands still"

fi; if [ -z "$ONLY" ]; then

agent; echo 'leave 60' >&3; event landed 60 > /dev/null || fail "leaving"; again power; fenced "after a loss of power"
S=$(settle); fenced "unsure"; [ "$S" = unsure ] && old '/root/touchdown-agent check /' > "$O/check.txt" 2>&1; grep -q 'this server is fenced' "$O/check.txt" || fail "it should not know how the landing ended: $S $(cat "$O/check.txt")"
S=$(old '/etc/touchdown-fence/agent settle alone'); [ "$(of "$S" how)" = stays ] && free "taken back" && ok "it loses its power in the middle: it comes back fenced, says that it does not know how it ended, and serves again once told, by the program that it kept" || fail "taking the fence away"

# Somebody else comes by SSH from the same place, as the user does who asks how it ended.
agent; knock; mkfifo "$W/second"; $SSH -p 2222 root@127.0.0.1 'read -r x; echo "still $x"' < "$W/second" > "$W/said" & SECOND=$!; exec 6> "$W/second"; sleep .5
echo 'leave 60' >&3; event landed 60 > /dev/null || fail "leaving"
echo commit >&3; C=$(event fenced 10) || fail "commit"; event left 20 > /dev/null || fail "the agent did not end well"; echo opened >&3; event way_on 20 > /dev/null || fail "the agent did not end"; fenced "committed"
ask; answered 3 && fail "a connection from before still gets answers"; exec 5>&-
echo here >&6; exec 6>&-; wait $SECOND; [ "$(cat "$W/said")" = "still here" ] || fail "a second connection by SSH from here was ended"
old 'curl -s -m 3 -o /dev/null http://10.0.2.2:9009; [ $? = 28 ]' || fail "it still reaches others"; old 'curl -s -m 3 -o /dev/null http://127.0.0.1:8000 && ping -c 1 -W 2 10.0.2.2 > /dev/null' || fail "it does not reach itself, or its gateway"
ok "committed: fenced in $(printf %.1f "$(of "$C" fence_ms)") ms. New and old connections get no answer and it reaches nobody, but it reaches itself and we reach it, also by a second connection from before"
[ "$(settle)" = moved ] || fail "it forgot that it moved"; again shutdown; fenced "after a restart"; [ "$(settle)" = moved ] && ok "it is still fenced after a restart, and knows why" || fail "it forgot over a restart"
[ "$(settle alone)" = stays ] && free "for good" && again shutdown && free "after another restart" && ok "taken back for good, nothing is left of the fence" || fail "taking it back"
fi

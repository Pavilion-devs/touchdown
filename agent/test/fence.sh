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

agent; echo 'leave 60' >&3; event landed 60 > /dev/null || fail "leaving"; again power; fenced "after a loss of power"
S=$(settle); fenced "unsure"; [ "$S" = unsure ] && old '/root/touchdown-agent check /' > "$O/check.txt" 2>&1; grep -q 'this server is fenced' "$O/check.txt" || fail "it should not know how the landing ended: $S $(cat "$O/check.txt")"
[ "$(settle alone)" = stays ] && free "taken back" && ok "it loses its power in the middle: it comes back fenced, says that it does not know how it ended, and serves again once told" || fail "taking the fence away"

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

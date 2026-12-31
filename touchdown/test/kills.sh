#!/usr/bin/env bash
# Kills something at a moment nobody chose, while a server lands on real Virtax, again and again: touchdown, its connection to
# the old server, the new machine, the receiver, or the old server's power.   kills.sh BIN_DIR OUT_DIR ROUNDS SEED [WHAT MILLISECONDS]
# After each, `touchdown settle` has to bring it to one of two ends: the old server serves and nothing is left on it, or the
# new one serves and has every order that anybody was told of. The clients know only the old address all the time.
# With FOLLOW set the new server has started before the landing, and its database follows the old one's (follow-kills.sh).
ROUNDS=${3:-10}; RANDOM=${4:-1}; FOLLOW=${FOLLOW:-}; . "$(dirname "$0")/common.sh"
PATIENCE=2; CARD="user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22,hostfwd=tcp:203.0.113.2:80-:80"
if [ -n "${PLACE:-}" ]; then road "$PLACE"; FIRST=1200; else old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 virtio-blk-pci "$CARD"; fi; shop
who(){ folk curl -s -m 2 -o /dev/null -D - "http://$OLD_AT:$SHOP/" -d '' | tr -d '\r' | sed -n 's/^X-Start: //p'; }
machine(){ vx machine list --label "touchdown$1=$N" --json | jq -r '[.. | .id? // empty][0] // empty'; }
# Nobody can pull the plug of a rented server. But its kernel can be told to start again at once, and to write nothing before. While it is
# held nobody can log in, so whoever tells it is there before.
near(){ rm -f "$W/off"; mkfifo "$W/off"; old 'read -r now && [ "$now" = now ] && echo b > /proc/sysrq-trigger' < "$W/off" 2> /dev/null & NEAR=$!; exec 4> "$W/off"; sleep 1; }
off(){ echo now >&4; sleep 5; kill $NEAR 2> /dev/null; for _ in $(seq 120); do old true 2> /dev/null && return; sleep 1; done; fail "the old server does not start"; }
declare -A DID ENDED; WHATS=(touchdown touchdown connection machine receiver power); : > "$O/rounds.txt"; began=$SECONDS
for n in $(seq "$ROUNDS"); do
  what=${WHATS[RANDOM % ${#WHATS[@]}]}; what=${5:-$what}; N=shop$n; sudo pkill -f test/client.py; clients; WAS=$(who); [ -n "$WAS" ] || fail "round $n: the old server does not serve"
  approach "$N" --open 80 --open 22 --pause 30 ${FOLLOW:+--follow} > /dev/null; PORT=$(at 22); PORT=${PORT##*:}
  echo rehearse >&3; E=$(event rehearsed 500) || fail "round $n: the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "round $n: the rehearsal does not pass: $E"
  # A landing of that kind is over about two seconds after the word for it, and half a second of them nobody is served.
  delay=$((RANDOM % (${#FOLLOW} ? 2200 : 8000))); delay=${6:-$delay}; RX=$(vx machine list --label "touchdown=$N" --json | jq -r '.. | objects | select(.name? | strings | endswith("-receiver")) | .id' | head -1)
  exec 4>&-; [ -z "${PLACE:-}" ] || near
  # From the moment on that the old server is about to be held, as before that there is nothing to break.
  if [ -n "${FOLLOW:-}" ]; then
    event following 300 > /dev/null || fail "round $n: nothing follows: $(grep not_following "$O/events.txt" | tail -1)"; sleep 2
    M=$(vx machine list --label "touchdown=$N" --json | jq -r --arg name "$N" '[.. | objects | select(.name? == $name) | .id][0] // empty'); [ -n "$M" ] || fail "round $n: there is no machine that follows"
    echo land >&3; event landing 60 > /dev/null || fail "round $n: the landing"
  else echo land >&3; event waiting 200 > /dev/null || fail "round $n: the landing"; M=$(machine -landing); fi
  sleep "$(printf '%d.%03d' $((delay / 1000)) $((delay % 1000)))"
  far=$(tail -1 "$O/events.txt" | jq -r .event); t=$(now)
  case $what in
    touchdown) kill -9 $T;; connection) pkill -9 -P $T;; machine) vx machine stop "$M" --force > /dev/null 2>&1;; receiver) vx machine stop "$RX" --force > /dev/null 2>&1;;
    power) if [ -n "${PLACE:-}" ]; then off; else sudo pkill -9 -F "$W/old.pid"; sleep 1; sudo rm -f "$W/old.pid"; start_old virtio-blk-pci "$CARD"; fi;;
  esac
  # Told in a shell of its own, as that ends when touchdown has just ended and nobody reads it any more. A receiver that is gone
  # before the agent was told to land is waited for as during the copy, which is two minutes.
  for _ in $(seq 2000); do kill -0 $T 2>/dev/null || break; grep -q '"event":"went_around"' "$O/events.txt" && (echo stop >&3) 2>/dev/null; sleep .1; done; kill -0 $T 2>/dev/null && fail "round $n, $what after $delay ms: touchdown does not end"; took=$(since "$t")
  tm settle "root@$OLD_AT" --name "$N" > "$O/settle.txt" 2> "$O/settle.err"; S=$(grep '"settled"' "$O/settle.txt"); end=$(of "${S:-{\}}" server)
  if [ "$end" != old ] && [ "$end" != new ]; then # only when the new machine is gone for good is somebody asked to decide
    grep -q take-back "$O/settle.err" "$O/events.txt" || S=$(tm settle "root@$OLD_AT" --name "$N" 2>&1 | tail -1); end=lost; M=$(machine -server); [ -z "$M" ] || fail "round $n, $what after $delay ms: it does not settle at once: $(cat "$O/settle.txt" "$O/settle.err") And then: $S"
  fi
  IS=; for _ in $(seq 60); do IS=$(who); [ -n "$IS" ] && break; sleep .5; done; sleep 1
  case $end in
    old) [ "$(old 'cat /proc/sys/kernel/random/boot_id')" = "$IS" ] || fail "round $n, $what after $delay ms: the old server should serve, and '$IS' does"; [ -z "$(traces)" ] || fail "round $n, $what after $delay ms: something is left on the old server: $(traces)"; [ "$(left "$N")" = 0 ] || fail "round $n: $(left "$N") things are left on Virtax";;
    new) [ -n "$IS" ] && [ "$IS" != "$WAS" ] && [ "$IS" = "$(new 'cat /proc/sys/kernel/random/boot_id')" ] || fail "round $n, $what after $delay ms: the new server should serve, and '$IS' does"; judge > /dev/null; [ -z "$BAD" ] || fail "round $n, $what after $delay ms: $(cat "$O/judged.txt")"
      M=$(machine -server); vx machine stop "$M" --force --wait > /dev/null; vx machine remove "$M" --disks all > /dev/null; tm settle "root@$OLD_AT" --name "$N" --take-back > "$O/back.txt" 2>&1 || fail "round $n: it cannot be taken back: $(cat "$O/back.txt")";;
    lost) [ -z "$IS" ] || fail "round $n, $what after $delay ms: nobody should serve, and '$IS' does"; tm settle "root@$OLD_AT" --name "$N" --take-back > "$O/back.txt" 2>&1 || fail "round $n: it cannot be taken back: $(cat "$O/back.txt")";;
  esac
  DID[$what]=$((${DID[$what]:-0} + 1)); ENDED[$end]=$((${ENDED[$end]:-0} + 1)); echo "$n $what $delay ms, after '$far', and $took s later touchdown had ended: $end" | tee -a "$O/rounds.txt"
done
ok "$ROUNDS times something was killed in the middle of a landing ($(for k in "${!DID[@]}"; do printf '%s %s, ' "$k" "${DID[$k]}"; done | sed 's/, $//')), in $((SECONDS - began)) s"
ok "${ENDED[old]:-0} times the old server served in the end, with nothing left on it, and ${ENDED[new]:-0} times the new one, with all orders. ${ENDED[lost]:-0} times the new machine was gone for good, and nobody served until told"
end

#!/usr/bin/env bash
# The gate: does Virtax start a server from a disk we wrote block by block?   gate.sh DISKS_DIR OUT_DIR
set -uo pipefail
. "$HOME/virtax-one/env"; H=$(cd "$(dirname "$0")" && pwd); D=$1; O=$2; mkdir -p "$O"; R=$O/results.txt; : > "$R"
say(){ echo "$*" | tee -a "$R"; }; die(){ say "GATE FAILED at: $*"; exit 1; }
now(){ date +%s.%N; }; since(){ echo "$(now) - $1" | bc | xargs printf '%.2f'; }
id(){ jq -er .id; }
addr(){ # the address of a machine
  for _ in $(seq 50); do a=$(vx machine get "$1" | grep -oE '10\.64\.[0-9]+\.[0-9]+' | head -1); [ -n "$a" ] && break; sleep .1; done; echo "$a"; }

clean(){ tr -d '\r' < "$O/console-$1.txt" | sed -E 's/\x1b\[[0-9;?]*[a-zA-Z]//g'; }
record(){ # machine name: keeps what its console says, from as soon as it runs
  ( vx machine wait "$1" running; script -qefc "timeout 200 vx machine console $1" "$O/console-$2.txt" < <(sleep 200) ) > /dev/null 2>&1 & }
report(){ # name ok: what the server says about itself, or the end of its console when it did not start
  [ "$2" = yes ] || { clean "$1" | grep -v '^ *$' | tail -12 | cut -c1-160 | sed 's/^/      | /' | tee -a "$R"; return; }
  for _ in $(seq 20); do grep -qa TD-END "$O/console-$1.txt" && break; sleep 1; done; clean "$1" | sed -n '/TD-REPORT/,/TD-END/p' | sed 's/^/      /' | tee -a "$R"; }

NET=$(vx network create --name gate --json | id) || die "network"
IMG=$(vx disk from-image docker.io/library/python:3.13-slim-bookworm --name receiver --json | id); vx disk wait "$IMG" || die "receiver image"
RX=$(vx machine create "$IMG" --name receiver --cpus 2 --memory 1G --net "eth0=$NET" --json -- python3 -c "$(cat "$H/receiver.py")" | id) || die "receiver machine"
vx machine wait "$RX" running || die "receiver start"
RXA=127.0.0.1:19000; up=no; vx machine tunnel "$RX" 9000 --listen 19000 > "$O/tunnel.txt" 2>&1 &
for i in $(seq 30); do [[ $(python3 "$H/send.py" "$RXA" find none 2>&1) == *'"device"'* ]] && { up=yes; break; }; sleep 1; done
[ $up = yes ] || { vx machine logs "$RX" | tail -5; die "no answer from the receiver at $RXA"; }

say "== 1. write disks raw, into a running machine, with no mount path"
put(){ # name file -> prints disk id
  local n=$1 f=$2 d s; s=$(stat -c %s "$f"); d=$(vx disk create "$((s / 1048576))M" --name "$n" --json | id) || return 1
  vx disk wait "$d" >&2; vx machine plug "$RX" block "$n" "$d" >&2 || return 1
  for i in $(seq 20); do python3 "$H/send.py" "$RXA" find "$n" 2>/dev/null | grep -q /dev/ && break; sleep .5; done
  local t; t=$(now); python3 "$H/send.py" "$RXA" write "$n" "$f" | tee -a "$R" >&2; [ "${PIPESTATUS[0]}" = 0 ] || return 1
  echo "   $n: $((s / 1048576)) MiB disk written and hash matches, $(since "$t") s" | tee -a "$R" >&2; echo "$d"; }
SRV=$(put server "$D/server.raw") || die "1, server disk"
CHAIN=$(put chain "$D/chain.raw") || die "1, chain boot disk"
KERN=$(put kernel "$D/kernel.raw") || die "1, kernel boot disk"

say "== 2. copy the server disk while the machine that wrote it still has it"
t=$(now); COPY=$(vx disk copy "$SRV" --name landed --json | id) || die "2"; vx disk wait "$COPY" || die "2, never ready"; say "   ready in $(since "$t") s"

say "== 3 and 4. start the copy from the separate boot disk, and reach it"
boot(){ # name bootdisk serverdisk
  local n=$1 b s m p a t ok=no; b=$(vx disk copy "$2" --name "$n-boot" --json | id); s=$(vx disk copy "$3" --name "$n-root" --json | id); vx disk wait "$b"; vx disk wait "$s"
  t=$(now); m=$(vx machine create "$b" --kind efi --name "$n" --cpus 2 --memory 2G --block "root=$s" --net "eth0=$NET" --json | id) || { say "   $n: refused"; return 1; }
  record "$m" "$n"
  a=$(addr "$m")
  python3 "$H/send.py" "$RXA" reach "http://$a:8080/" > "$O/page-$n.txt" 2>&1 && ok=yes
  say "   $n: app answered: $ok, $(since "$t") s after asking for the machine; $(head -1 "$O/page-$n.txt")"
  report "$n" $ok
  vx machine get "$m" > "$O/machine-$n.txt" 2>&1; vx machine stop "$m" --force --wait; vx machine remove "$m" --disks all; [ $ok = yes ]; }
boot chain "$CHAIN" "$COPY"; A=$?
boot kernel "$KERN" "$COPY"; B=$?

say "== 5. warm landing: the kernel is already up and waiting when the disk arrives"
land(){ # machine name: copies the server's disk, gives it to the waiting machine, and times it
  local m=$1 n=$2 a s t ok=no; a=$(addr "$m")
  t=$(now); s=$(vx disk copy "$SRV" --name "$n-root" --json | id); vx disk wait "$s"; say "   $n: disk copied at $(since "$t") s"
  vx machine plug "$m" block root "$s" > "$O/plug-$n.txt" 2>&1 || { say "   $n: plug refused: $(tail -2 "$O/plug-$n.txt")"; return 1; }; say "   $n: plugged at $(since "$t") s"
  python3 "$H/send.py" "$RXA" reach "http://$a:8080/" > "$O/page-$n.txt" 2>&1 && ok=yes
  say "   $n: app answered: $ok, $(since "$t") s after asking for the disk copy; $(head -1 "$O/page-$n.txt")"; report "$n" $ok; }
gone(){ vx machine stop "$1" --force --wait; vx machine remove "$1" --disks all; }
b=$(vx disk copy "$KERN" --name warm-boot --json | id); vx disk wait "$b"; t=$(now)
W=$(vx machine create "$b" --kind efi --name warm --cpus 2 --memory 2G --net "eth0=$NET" --json | id) || die "5, waiting machine"
record "$W" warm; for i in $(seq 160); do clean warm 2>/dev/null | grep -q 'waiting for the server disk' && break; sleep .25; done; say "   waiting for its disk after $(since "$t") s"
t=$(now); P=$(vx machine capture "$W" --name waiting --json | id) && vx point wait "$P" && say "   captured while waiting, point ready in $(since "$t") s"
land "$W" warm; gone "$W"

say "== 5b. the same, from the point: one waiting machine serves every rehearsal"
if [ -n "${P:-}" ]; then
  t=$(now); b=$(vx disk copy "$(vx point get "$P" --json | jq -r '.disks[] | select(.name == "boot") | .disk')" --name forked-boot --json | id); vx disk wait "$b"
  if F=$(vx machine create "$b" --point "$P" --name forked --net "eth0=$NET" --wait --json | id); then say "   running from the point after $(since "$t") s"; record "$F" forked; sleep 1; land "$F" forked; gone "$F"; else say "   refused"; fi; fi

say "== 5c. a plain start against a warm landing: seconds from asking for the last disk copy to the app's answer"
timed(){ # plain|warm
  local b m s a t; case $1 in
    plain) b=$(vx disk copy "$CHAIN" --name t-boot --json | id); vx disk wait "$b" > /dev/null; t=$(now)
      s=$(vx disk copy "$COPY" --name t-root --json | id); vx disk wait "$s" > /dev/null
      m=$(vx machine create "$b" --kind efi --name t --cpus 2 --memory 2G --block "root=$s" --net "eth0=$NET" --json | id);;
    warm) b=$(vx disk copy "$(vx point get "$P" --json | jq -r '.disks[] | select(.name == "boot") | .disk')" --name t-boot --json | id); vx disk wait "$b" > /dev/null
      m=$(vx machine create "$b" --point "$P" --name t --net "eth0=$NET" --wait --json | id); sleep 1; t=$(now)
      s=$(vx disk copy "$COPY" --name t-root --json | id); vx disk wait "$s" > /dev/null; vx machine plug "$m" block root "$s" > /dev/null;; esac
  a=$(addr "$m"); python3 "$H/send.py" "$RXA" reach "http://$a:8080/" > "$O/page-t.txt" 2>&1 && since "$t" || echo none
  gone "$m" > /dev/null 2>&1; }
pkill -f 'vx machine console'; PL=""; WA=""
for i in 1 2 3 4 5; do
  if [ $((i % 2)) = 1 ]; then x=$(timed plain); y=$(timed warm); else y=$(timed warm); x=$(timed plain); fi
  PL="$PL $x"; WA="$WA $y"; say "   round $i: plain $x, warm $y (load $(cut -d' ' -f1 /proc/loadavg))"; done
mid(){ tr ' ' '\n' | grep . | sort -g | sed -n 3p; }; say "   middle of five: plain $(echo "$PL" | mid) s, warm $(echo "$WA" | mid) s"

say "== 6. how many live copies before layers become a problem"
LAST=""; for i in $(seq "${COPIES:-10}"); do
  python3 "$H/send.py" "$RXA" patch server > /dev/null || { say "   write failed at copy $i"; break; }
  t=$(now); c=$(vx disk copy "$SRV" --name "n$i" --json 2>"$O/copy.err" | id) || { say "   refused at copy $i: $(cat "$O/copy.err")"; break; }
  timeout 60 vx disk wait "$c" >/dev/null || { say "   copy $i not ready in 60 s: $(vx disk get "$c" | tail -3)"; break; }
  e=$(since "$t"); [ -n "$LAST" ] && vx disk remove "$LAST" >/dev/null; LAST=$c
  case $i in 1|10|20|40|60|80|100) say "   copy $i ready in $e s";; esac; done
say "   read back after the copies: $(python3 "$H/send.py" "$RXA" hash server)"

[ $A = 0 ] && say "GATE PASSED: handing over to the server's own boot menu works" && exit 0
[ $B = 0 ] && say "GATE PASSED, on the fallback: the server's kernel has to be on the boot disk" && exit 0
die "3 and 4, neither boot disk started the server"

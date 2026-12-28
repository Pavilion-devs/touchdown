#!/usr/bin/env bash
# Copies a disk while programs write to it, on this machine's own kernel, and does its best to go wrong on the way.
#   sudo busy-disk.sh BIN_DIR OUT_DIR      needs root, sgdisk, e2fsprogs and python3; uses loop devices and 6 GB
set -uo pipefail
BIN=$(realpath "$1"); mkdir -p "$2"; O=$(realpath "$2"); H=$(cd "$(dirname "$0")" && pwd); W=$(mktemp -d /var/tmp/td.XXXX); R=$O/results.txt; : > "$R"
say(){ echo "$*" | tee -a "$R"; }
fail(){ say "FAILED: $*"; tail -5 "$O"/events*.txt "$O"/agent*.err "$O/receiver.txt" 2>/dev/null; exit 1; }
tidy(){ exec 3>&-; kill $(jobs -p) 2>/dev/null; sleep .3; for m in two one/two one; do umount -l "$W/$m" 2>/dev/null; done; losetup -d $SRC $DST 2>/dev/null; rm -rf "$W"; }
trap tidy EXIT
ok(){ say "ok    $*"; }
event(){ # name seconds [how many of them]: waits for it and prints the last one
  for _ in $(seq $(($2 * 20))); do [ "$(grep -c "\"event\":\"$1\"" "$E")" -ge "${3:-1}" ] && { grep "\"event\":\"$1\"" "$E" | tail -1; return; }
    grep -q '"event":"failed"' "$E" && [ "$1" != failed ] && return 1; sleep .05; done; return 1; }
of(){ python3 -c 'import json,sys; print(json.loads(sys.argv[1])[sys.argv[2]])' "$1" "$2"; }
acks(){ echo $((10#$(cat "$W/ack1") + 10#$(cat "$W/ack2"))); }
moving(){ local a; a=$(acks); for _ in $(seq 40); do sleep .05; [ "$(acks)" != "$a" ] && return 0; done; return 1; }
same(){ cmp -s -n $((MB << 20)) "$W/src.img" "$W/dst.img"; } # the files behind both disks; fails if either is shorter
start(){ # number, then the agent's options
  E=$O/events$1.txt; : > "$E"; rm -f "$W/orders"; mkfifo "$W/orders"; "$BIN/touchdown-agent" copy "$W/one" --to 127.0.0.1:9000 --disk "$DST" "${@:2}" < "$W/orders" > "$E" 2> "$O/agent$1.err" & A=$!; exec 3> "$W/orders"; echo $KEY >&3; }

say "== $(uname -r), $(nproc) processors"
MB=2048; truncate -s ${MB}M "$W/src.img"; truncate -s $((MB + 64))M "$W/dst.img"
sgdisk -n1:2048:+1400M -n2:0:+500M "$W/src.img" > /dev/null # and 140 MB of nothing at the end
SRC=$(losetup -fP --show "$W/src.img"); DST=$(losetup -f --show "$W/dst.img"); mkfs.ext4 -q "$DST"
mkdir "$W/one"; mkfs.ext4 -q "${SRC}p1"; mkfs.ext4 -q "${SRC}p2"; mount -o discard "${SRC}p1" "$W/one"; mkdir "$W/one/two" "$W/two"; mount "${SRC}p2" "$W/one/two"; mount --bind "$W/one/two" "$W/two"
cp -a /usr/lib/python3* /usr/include "$W/one/" 2>/dev/null; sync
python3 "$H/writer.py" "$W/one" "$W/ack1" & python3 "$H/writer.py" "$W/one/two" "$W/ack2" & sleep 1
sysctl -qw kernel.bpf_stats_enabled=1 # has the kernel time every program
"$BIN/touchdown-agent" check "$W/one" >> "$R" || fail "check"
KEY=$(od -An -N32 -tx1 /dev/urandom | tr -d " \n"); "$BIN/touchdown-receiver" 127.0.0.1:9000 <<< $KEY 2> "$O/receiver.txt" & sleep .3

start 1 --audit 400
event tracking 20 > /dev/null || fail "tracking"; sleep .5
ss -K dst 127.0.0.1 dport = 9000 > /dev/null 2>&1; echo "      link cut during the first round"
C=$(event copied 120) || fail "first round"; say "      first round: $(($(of "$C" sent) >> 20)) MiB in $(of "$C" seconds) s, while $(acks) writes were confirmed"
! same && ok "after the first round alone the copy differs, as it should" || fail "the server wrote nothing during the first round, or the comparison does not work"
for i in 1 2 3; do
  [ $i = 2 ] && { ss -K dst 127.0.0.1 dport = 9000 > /dev/null 2>&1; echo "      link cut again"; }
  [ $i = 3 ] && { rm -rf "$W/one/include"; fstrim "$W/one"; fallocate -l 300M "$W/one/large"; }
  sleep 1; before1=$((10#$(cat "$W/ack1"))); before2=$((10#$(cat "$W/ack2"))); echo cut >&3; C=$(event cut 60 $i) || fail "cut $i"
  cp --sparse=always "$W/dst.img" "$W/cut.img"; echo go >&3
  # A device for each, by where it starts. Those that the kernel makes for partitions are gone for a moment whenever something has them read again.
  L1=$(losetup -f --show -o 1M --sizelimit 1400M "$W/cut.img") && L2=$(losetup -f --show -o 1401M --sizelimit 500M "$W/cut.img") || fail "the test itself: no device for the partitions of cut $i"
  for p in 1 2; do l=L$p; e2fsck -fn "${!l}" > "$O/fsck.txt" 2>&1 || { cat "$O/fsck.txt"; grep -q "trying to open" "$O/fsck.txt" && fail "the test itself: partition $p of cut $i cannot be opened"; fail "cut $i: partition $p has errors"; }; done
  mkdir -p "$W/m1" "$W/m2"; mount -o ro "$L1" "$W/m1"; mount -o ro "$L2" "$W/m2"
  got1=$((10#$(tail -1 "$W/m1/log" | cut -c1-12))); got2=$((10#$(tail -1 "$W/m2/log" | cut -c1-12))); umount "$W/m1" "$W/m2"; losetup -d "$L1" "$L2"
  [ $got1 -ge $before1 ] && [ $got2 -ge $before2 ] || fail "cut $i lacks confirmed writes: $got1 of $before1, $got2 of $before2"
  ok "cut $i: both filesystems clean, all confirmed writes there; writes held for $(printf %.0f "$(of "$C" frozen_ms)") ms, $(of "$C" left) chunks left, try $(of "$C" tries) $(of "$C" why)"; done
moving || fail "the server did not go on after the cuts"
A1=$(event audited 60) && ok "audit: the whole disk read again in $(of "$A1" seconds) s, no write went unseen; the kernel left out one copy of a program $(of "$A1" left_out) times" || fail "audit"
say "      tracking costs $(bpftool -j prog show 2> /dev/null | python3 -c 'import json,sys; p=[p for p in json.load(sys.stdin) if p.get("name","").startswith(("issued_","completed_"))]; print(sum(x.get("run_time_ns",0) for x in p) // max(1, max(x.get("run_cnt",0) for x in p)))' 2> /dev/null || echo "?") ns for each request on this machine"
echo land >&3; C=$(event landed 60) || fail "landing"
moving && fail "writes went on during the landing"
same && ok "landing: writes held for $(printf %.0f "$(of "$C" frozen_ms)") ms so far, and all $MB MiB are the same: $(head -c $((MB << 20)) "$W/dst.img" | sha256sum | cut -c1-32)" || fail "landing: the copy differs"
echo thaw >&3; C=$(event thawed 10) || fail "thaw"; [ "$(of "$C" held)" = True ] || fail "the hold did not last"
moving && ok "the server goes on after the landing was called off" || fail "the server stands still after the thaw"

dd if=/dev/urandom of="$W/src.img" bs=64K count=1 seek=$(((MB - 60) * 16)) conv=notrunc status=none # behind the kernel's back
C=$(event failed 60) && [[ $(of "$C" why) == *"no write to it was seen"* ]] && ok "a write that the kernel did not report was found, and ended the move" || fail "a write that went unseen was not found"
wait $A; moving || fail "the server stands still after the agent gave up"

start 2 --hold 8; event copied 120 > /dev/null || fail "second move"
echo land >&3; event landed 60 > /dev/null || fail "second landing"; moving && fail "writes went on during the second landing"
sleep 6; moving && ok "the watchdog let the server go on when the time was up" || fail "the watchdog did not let go in time"
echo thaw >&3; C=$(event thawed 10); [ "$(of "$C" held)" = False ] && ok "and the agent knows that the landing is void" || fail "the agent takes a landing as good that ran out"
echo land >&3; event landed 60 2 > /dev/null || fail "third landing"; moving && fail "writes went on during the third landing"
pkill -TERM -f 'touchdown-agent watchdog'; kill -9 $A; sleep .2; moving && ok "the agent was killed while it held the server, and the server went on" || fail "the server stands still after the agent was killed"
sleep .3; pgrep -f 'touchdown-agent watchdog' > /dev/null && fail "the watchdog outlived the agent"

start 3; event linked 20 > /dev/null || fail "third move"; echo cut >&3; echo stop >&3
for _ in $(seq 60); do kill -0 $A 2> /dev/null || break; sleep .05; done; kill -0 $A 2> /dev/null && fail "told to stop in the first round, the agent goes on"
wait $A || fail "the agent takes an order to stop for a failure"; grep -q '"event":"copied"' "$E" && fail "the first round was over too soon to test this"
moving && ok "an order to stop ends the first round at once" || fail "the server stands still after the stop"
say "PASSED"

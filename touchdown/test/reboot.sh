#!/usr/bin/env bash
# What a machine of Virtax does when it starts itself again, with one value or another left in one page of its memory.
#   reboot.sh BIN_DIR OUT_DIR [SYSTEM]
# It keeps its memory then, and its firmware reads the page at 0x80B000 before it has written there. The first byte stands for how the
# machine's memory is encrypted: 1 is AMD's SEV, with more about that behind it, and 2 is Intel's TDX. docs/ENGINEERING.md tells of it.
# Until Virtax clears that page, a server does not come back from the last two.
SYSTEM=${3:-debian-12}; . "$(dirname "$0")/common.sh"
own_address "$SYSTEM"; old_server "$URL" virtio-blk-pci "$CARD"; shop; clients
approach shop --open 80 --open 22 --pause 60; PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"
echo land >&3; E=$(event landed 200) || fail "the landing"; steps "$E"; M=$(of "$E" machine); sleep 15; sudo pkill -f test/client.py
say "== $SYSTEM, Linux $(new uname -r)"; new 'cat > /root/leave.py' < "$TESTS/leave.py"
up(){ local t=$SECONDS; while [ $((SECONDS - t)) -lt "$1" ]; do N=$(new 'cat /proc/sys/kernel/random/boot_id' 2> /dev/null) && [ -n "$N" ] && [ "$N" != "$WAS" ] && return 0; sleep .5; done; return 1; }
boots(){ sudo journalctl -u virtax-worker --no-pager | grep "restarted itself" | grep "$M" | grep -o "boots=[0-9]*" | tail -1 | cut -d= -f2; }
for value in 0 3 255 1 "1 4096" 2; do
  for _ in 1 2 3 4 5; do got=$(new "systemctl stop orders postgresql 'snapd*' unattended-upgrades 2> /dev/null; sync; echo 3 > /proc/sys/vm/drop_caches; python3 /root/leave.py $value" 2>&1) && break; sleep 2; done
  [[ $got = *" of the page"* ]] || { bad "$value: $got"; continue; }
  left=${value/ 4096/ in the whole page}; WAS=$(new 'cat /proc/sys/kernel/random/boot_id'); t=$(now); before=$(boots); new 'sync; echo 1 > /proc/sys/kernel/sysrq; (sleep .3; echo b > /proc/sysrq-trigger) > /dev/null 2>&1 &'; sleep 2
  if up 60; then ok "with $left left there it is back after $(since "$t") s"; continue; fi
  [ "$value" = "1 4096" ] || [ "$value" = 2 ] || { bad "with $left left there it is not back after $(since "$t") s"; }
  say "      with $left left there it is not back after $(since "$t") s, and started $(($(boots) - ${before:-0})) times"
  vx machine stop "$M" --force --wait > /dev/null; vx machine start "$M" > /dev/null; up 120 && ok "stopped and started from outside, it is back" || bad "stopped and started from outside, it is not back"
done
end

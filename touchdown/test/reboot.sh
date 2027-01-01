#!/usr/bin/env bash
# What a machine of Virtax does when it starts itself again, with one value or another left in one page of its memory.
#   reboot.sh BIN_DIR OUT_DIR SYSTEM NUMBER
SYSTEM=${3:-debian-12}; . "$(dirname "$0")/common.sh"
own_address "$SYSTEM"
old_server "$URL" virtio-blk-pci "$CARD"; shop; clients
approach shop --open 80 --open 22 --pause 60; PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"
echo land >&3; E=$(event landed 200) || fail "the landing"; steps "$E"; M=$(of "$E" machine); sleep 15; sudo pkill -f test/client.py
say "== $SYSTEM, Linux $(new uname -r), machine $M"
new 'cat > /root/leave.py' < "$TESTS/leave.py"
up(){ for _ in $(seq "$1"); do N=$(new 'cat /proc/sys/kernel/random/boot_id' 2> /dev/null) && [ -n "$N" ] && [ "$N" != "$WAS" ] && return 0; sleep 1; done; return 1; }
boots(){ sudo journalctl -u virtax-worker --no-pager | grep "restarted itself" | grep "$M" | grep -o "boots=[0-9]*" | tail -1; }
for value in 0 1 2 3 0 1 255; do
  for _ in 1 2 3 4 5; do got=$(new "systemctl stop orders postgresql 'snapd*' unattended-upgrades 2> /dev/null; sync; echo 3 > /proc/sys/vm/drop_caches; python3 /root/leave.py $value" 2>&1) && break; sleep 2; done
  say "      $got"; WAS=$(new 'cat /proc/sys/kernel/random/boot_id'); t=$(now)
  new 'sync; echo 1 > /proc/sys/kernel/sysrq; (sleep .3; echo b > /proc/sysrq-trigger) > /dev/null 2>&1 &'; sleep 2
  if up 60; then say "      left $value: it is back after $(since "$t") s, $(boots)"
  else say "      left $value: NOT back after $(since "$t") s, $(boots), and then $(sleep 2; boots)"
    vx machine stop "$M" --force --wait > /dev/null; vx machine start "$M" > /dev/null; up 90 && say "      stopped and started from outside: it is back" || say "      stopped and started from outside: NOT back"; fi
done
end

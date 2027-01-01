#!/usr/bin/env bash
# Whether a landed server comes back when it starts itself again, whatever its programs left in its memory.   reboot.sh BIN_DIR OUT_DIR [SYSTEM]
# A machine of Virtax keeps its memory then, and its firmware reads the page at 0x80B000 before it has written there. The first byte stands for
# how the memory is encrypted: 1 is AMD's SEV, with more about that behind it, and 2 is Intel's TDX. docs/ENGINEERING.md tells of it.
# Touchdown has Linux leave that page alone. What happens with one value or another in it is said here too, and is not Touchdown's doing.
SYSTEM=${3:-debian-12}; . "$(dirname "$0")/common.sh"
own_address "$SYSTEM"; old_server "$URL" virtio-blk-pci "$CARD"; shop; clients
approach shop --open 80 --open 22 --pause 60; PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"
echo land >&3; E=$(event landed 200) || fail "the landing"; steps "$E"; M=$(of "$E" machine); sleep 15; sudo pkill -f test/client.py
say "== $SYSTEM, Linux $(new uname -r)"; new 'cat > /root/page.py' < "$TESTS/page.py"
up(){ local t=$SECONDS; while [ $((SECONDS - t)) -lt "$1" ]; do N=$(new 'cat /proc/sys/kernel/random/boot_id' 2> /dev/null) && [ -n "$N" ] && [ "$N" != "$WAS" ] && return 0; sleep .5; done; return 1; }
boots(){ sudo journalctl -u virtax-worker --no-pager | grep "restarted itself" | grep "$M" | grep -o "boots=[0-9]*" | tail -1 | cut -d= -f2; }
restart(){ WAS=$(new 'cat /proc/sys/kernel/random/boot_id'); t=$(now); before=$(boots); new "${1:-sync; echo 1 > /proc/sys/kernel/sysrq; (sleep .3; echo b > /proc/sysrq-trigger) > /dev/null 2>&1 &}" 2> /dev/null; sleep 2; up 60; }
spared(){ new 'grep -qi "^ *0080b000-0080bfff : reserved" /proc/iomem'; }

say "== nothing gets into that page"
spared && ok "Linux leaves it alone: $(new 'grep -i "0080b000" /proc/iomem')" || bad "Linux uses it: $(new 'grep -i "^ *00[0-9a-f]*-" /proc/iomem' | head -12 | tr '\n' '|')"
say "      where its kernel is in memory: $(new 'dmesg | grep -i kaslr | tail -2' | tr '\n' '|')"
quiet="systemctl stop orders postgresql 'snapd*' unattended-upgrades 2> /dev/null; sync; echo 3 > /proc/sys/vm/drop_caches"
got=$(new "$quiet; python3 /root/page.py take" 2>&1); [[ $got = not* ]] && ok "a program that takes what memory there is doesn't get it ($got)" || bad "a program gets it: $got"
for turn in 1 2 3; do restart || { bad "it is not back after $(since "$t") s"; break; }; done; [ -n "$N" ] && ok "it started itself again $turn times, and is back"
new 'update-grub' > "$O/update-grub.txt" 2>&1 && restart && spared && ok "its own tools made its boot menu again, and Linux still leaves the page alone" || bad "after its boot menu was made again it is not back, or uses the page: $(tail -2 "$O/update-grub.txt" | tr '\n' '|')"

say "== what Virtax's firmware makes of one value or another there"
for value in 0 3 255 1 "1 4096" 2; do
  left=${value/ 4096/ in all of it}; got=$(new "python3 /root/page.py put $value" 2>&1) || { bad "$left cannot be put there: $(tail -1 <<< "$got")"; continue; }
  if restart; then say "      $left: back after $(since "$t") s"; continue; fi
  say "      $left: not back after $(since "$t") s, started $(($(boots) - ${before:-0})) times"
  [ "${value%% *}" = 1 ] || [ "$value" = 2 ] || bad "$left should do no harm"
  vx machine stop "$M" --force --wait > /dev/null; vx machine start "$M" > /dev/null; up 120 && ok "stopped and started from outside, it is back" || bad "stopped and started from outside, it is not back"
done
end

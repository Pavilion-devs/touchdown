#!/usr/bin/env bash
# Whether a server gets to where it cannot start itself again without anybody's doing.   byte.sh BIN_DIR OUT_DIR [SYSTEM]
# reboot.sh shows that a machine of Virtax does not come back with a 2 at 0x80B000. Here a PostgreSQL writes much, nobody puts anything anywhere,
# and as soon as a 2 is there the server starts itself again. Touchdown has Linux leave that page alone, and that is taken back first.
SYSTEM=${3:-debian-12}; . "$(dirname "$0")/common.sh"
own_address "$SYSTEM"; old_server "$URL" virtio-blk-pci "$CARD"; shop; clients
approach shop --open 80 --open 22 --pause 60; PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"
echo land >&3; E=$(event landed 200) || fail "the landing"; steps "$E"; M=$(of "$E" machine); sleep 10; sudo pkill -f test/client.py
WAS=$(new 'cat /proc/sys/kernel/random/boot_id'); new 'sed -i "s/ memmap=4K.\{1,2\}0x80B000//" /boot/grub/grub.cfg; grep -c memmap= /boot/grub/grub.cfg; sync' > "$O/menu.txt"; vx machine stop "$M" --force --wait > /dev/null; vx machine start "$M" > /dev/null
for _ in $(seq 120); do N=$(new 'cat /proc/sys/kernel/random/boot_id' 2> /dev/null); [ -n "$N" ] && [ "$N" != "$WAS" ] && break; N=; sleep .5; done; [ -n "$N" ] || fail "it is not back with Linux using that page"
new 'cat > /root/page.py' < "$TESTS/page.py"; page=$(new 'python3 /root/page.py show' 2>&1); [[ $page = *reserved* || $page = *rror* ]] && fail "Linux does not use that page: $page"; say "      Linux uses that page again: $page"
say "== $SYSTEM, Linux $(new uname -r)"; new 'cat > /root/byte.py' < "$TESTS/byte.py"
new 'cat > /usr/local/bin/junk; cd /; su postgres -c "psql -qc \"create table junk (what text)\""; systemd-run -q --unit junk --uid postgres /bin/bash /usr/local/bin/junk' << 'JUNK' || fail "the service that writes much"
while psql -qc "truncate junk" -c "insert into junk select repeat(md5(i::text), 30) from generate_series(1, 40000) i" -c "select count(*) from junk" > /dev/null; do :; done
JUNK
for round in 1 2 3; do
  WAS=$(new 'cat /proc/sys/kernel/random/boot_id'); new 'timeout 700 python3 /root/byte.py 2 600' > "$O/byte-$round.txt" 2>&1; got=$?
  say "      the first 16 bytes there, each time they were others:"; tail -12 "$O/byte-$round.txt" | sed 's/^/        /' | tee -a "$R"
  grep -q "log is at" "$O/byte-$round.txt" || { bad "nobody could look into it: $(tail -1 "$O/byte-$round.txt")"; break; }
  [ $got = 0 ] || { say "      no 2 in ten minutes"; break; }
  t=$(now); new 'echo 1 > /proc/sys/kernel/sysrq; (sleep .1; echo b > /proc/sysrq-trigger) > /dev/null 2>&1 &'; sleep 2
  for _ in $(seq 120); do N=$(new 'cat /proc/sys/kernel/random/boot_id' 2> /dev/null); [ -n "$N" ] && [ "$N" != "$WAS" ] && break; N=; sleep .5; done
  if [ -n "$N" ]; then say "      restarted with that, it is back after $(since "$t") s"; new 'systemd-run -q --unit junk --uid postgres /bin/bash /usr/local/bin/junk'; continue; fi
  ok "restarted with that, it is not back after $(since "$t") s: $(sudo journalctl -u virtax-worker --no-pager | grep "restarted itself" | grep "$M" | grep -o "boots=[0-9]*" | tail -1)"
  vx machine stop "$M" --force --wait > /dev/null; vx machine start "$M" > /dev/null
  for _ in $(seq 120); do N=$(new 'cat /proc/sys/kernel/random/boot_id' 2> /dev/null); [ -n "$N" ] && [ "$N" != "$WAS" ] && break; N=; sleep .5; done; [ -n "$N" ] && ok "stopped and started from outside, it is back" || bad "stopped and started from outside, it is not back"
  break
done
end

#!/usr/bin/env bash
# Whether all that a new server says over its serial port gets out.   serial.sh BIN_DIR OUT_DIR SYSTEM NUMBER
SYSTEM=${3:-ubuntu-24.04}; . "$(dirname "$0")/common.sh"
own_address "$SYSTEM"
old_server "$URL" virtio-blk-pci "$CARD"; shop; clients
approach shop --open 80 --open 22 --pause 60; PORT=$(at 22); PORT=${PORT##*:}
echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"
echo land >&3; E=$(event landed 200) || fail "the landing"; steps "$E"; sleep 15; sudo pkill -f test/client.py
say "== $SYSTEM, Linux $(new uname -r)"
new 'cat > /root/serial.py' < "$TESTS/serial.py"
for noise in none kernel login both; do new "python3 /root/serial.py 150 $noise" 2>&1 | tee -a "$R"; done
new 'journalctl -b -k --no-pager | grep -i "ttyS\|irq 4\|8250" | head; cat /proc/cmdline' | tee -a "$R"
end

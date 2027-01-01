#!/usr/bin/env bash
# Lands a server whose serial port is stuck from the moment it starts: what programs write there stays in it.   stuck.sh BIN_DIR OUT_DIR [SYSTEM]
# By that port a new server says that it is ready. The kernel's own lines still get out.
SYSTEM=${3:-debian-12}; . "$(dirname "$0")/common.sh"
own_address "$SYSTEM"; old_server "$URL" virtio-blk-pci "$CARD"; shop; clients
say "== $SYSTEM, Linux $(old uname -r)"
# The login prompt opens the port anew when it starts, so it is stopped again and again.
old 'cat > /usr/local/bin/stuck.py; printf "[Unit]\nDefaultDependencies=no\nAfter=dev-ttyS0.device systemd-remount-fs.service\n[Service]\nExecStart=/usr/bin/python3 /usr/local/bin/stuck.py\n[Install]\nWantedBy=sysinit.target\n" > /etc/systemd/system/stuck.service
  systemctl daemon-reload; systemctl enable -q --now stuck; sleep 2; systemctl is-active stuck' <<'E2' || fail "the port is not stopped"
import os, termios, time
while True:
    try:
        port = os.open("/dev/ttyS0", os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        for _ in range(100):
            termios.tcflow(port, termios.TCOOFF)
            time.sleep(0.01)
        os.close(port)
    except (OSError, termios.error):
        time.sleep(0.01)
E2
approach shop --open 80 --open 22 --pause 60; PORT=$(at 22); PORT=${PORT##*:}
t=$(now); echo rehearse >&3; E=$(event rehearsed 500) || fail "the rehearsal"; [ "$(of "$E" passed)" = true ] || fail "the rehearsal does not pass: $E"
ok "the rehearsal passes, $(printf %.1f "$(of "$E" up_seconds)") s after the copy got its disk, and is over after $(since "$t") s"
echo land >&3; E=$(event landed 200) || fail "the landing"; steps "$E"; took=$(jq '.steps.start_ms / 1000' <<< "$E")
flows 200 || fail "nobody is served"; judge
N=$(new 'journalctl -b -k --no-pager | grep -c "the serial port was stuck"'); [ "$N" -gt 0 ] && ok "the new server found its port stuck $N times" || bad "the new server never found its port stuck"
[ "$(echo "$took < 8" | bc)" = 1 ] && ok "nobody waited for that port: the new server had started after $(printf %.1f "$took") s" || bad "the new server took $took s to start"
end

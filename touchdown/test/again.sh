#!/usr/bin/env bash
# Starts copies of the same server on real Virtax again and again, for what goes wrong only now and then.   again.sh BIN_DIR OUT_DIR TIMES [close]
# With `close` the server's cards get their names just when networkd starts, which is a matter of chance otherwise.
. "$(dirname "$0")/common.sh"
old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 virtio-blk-pci "user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22,hostfwd=tcp:203.0.113.2:80-:80"
[ "${4:-}" = close ] && { old 'mkdir -p /etc/systemd/system/systemd-udev-trigger.service.d; cat > /usr/local/sbin/close; chmod +x /usr/local/sbin/close
  printf "[Service]\nExecStartPre=/usr/local/sbin/close\n" > /etc/systemd/system/systemd-udev-trigger.service.d/close.conf; systemctl daemon-reload' <<< '#!/bin/bash
until [ "$(systemctl show -P ActiveState systemd-networkd)" != inactive ] || [ $SECONDS -gt 5 ]; do :; done; sleep 0.0$((RANDOM % 6))' || fail "close names"; }
shop; approach again
for i in $(seq "$3"); do echo rehearse >&3; E=$(event rehearsed 400 "$i") || fail "rehearsal $i"
  [ "$(of "$E" passed)" = true ] && UP="${UP:-} $(printf %.1f "$(of "$E" up_seconds)")" || bad "rehearsal $i: $(jq -r '.why // (.found | map(select(.bad) | .what) | join("; "))' <<< "$E")"; done
say "      up after$(tr ' ' '\n' <<< "$UP" | sort -n | tr '\n' ' ') s"
end

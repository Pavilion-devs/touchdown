#!/usr/bin/env bash
# Starts copies of the same server on real Virtax again and again, for what goes wrong only now and then.   again.sh BIN_DIR OUT_DIR TIMES
. "$(dirname "$0")/common.sh"
old_server https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2 virtio-blk-pci "user,model=virtio-net-pci,hostfwd=tcp:203.0.113.2:2222-:22,hostfwd=tcp:203.0.113.2:80-:80"
shop; approach again
for i in $(seq "$3"); do echo rehearse >&3; E=$(event rehearsed 400 "$i") || fail "rehearsal $i"
  [ "$(of "$E" passed)" = true ] && UP="${UP:-} $(printf %.1f "$(of "$E" up_seconds)")" || bad "rehearsal $i: $(jq -r '.why // (.found | map(select(.bad) | .what) | join("; "))' <<< "$E")"; done
say "      up after$(tr ' ' '\n' <<< "$UP" | sort -n | tr '\n' ' ') s"
end

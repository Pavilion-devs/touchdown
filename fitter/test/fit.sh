#!/usr/bin/env bash
# Fits the disk of a stubborn server, and starts it on other hardware, as Virtax has it: UEFI, virtio, another card. It starts the
# way it does there: the server's kernel is up and waits before there is a disk, fits that when it comes, and goes on with it.
#   fit.sh BIN_DIR OUT_DIR debian-12|ubuntu-22.04|ubuntu-24.04      needs KVM, qemu, ovmf, mtools, dosfstools, and root by sudo
# The server starts by BIOS from a SATA disk, has a fixed address and a mount whose disk is gone, a start-up image with no
# drivers but its own, a program that uses the old address only, and one that somebody started by hand.
set -uo pipefail
BIN=$(realpath "$1"); H=$(cd "$(dirname "$0")" && pwd); D=$3; mkdir -p "$2"; O=$(realpath "$2"); W=$(mktemp -d /var/tmp/fit.XXXX); R=$O/results.txt; : > "$R"
case $D in
  debian-12) URL=https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-generic-amd64.qcow2; P=2212;;
  ubuntu-22.04) URL=https://cloud-images.ubuntu.com/jammy/current/jammy-server-cloudimg-amd64.img; P=2222;;
  ubuntu-24.04) URL=https://cloud-images.ubuntu.com/noble/current/noble-server-cloudimg-amd64.img; P=2242;;
esac
say(){ echo "$D: $*" | tee -a "$R"; }; ok(){ say "ok    $*"; }
fail(){ say "FAILED: $*"; for f in "$O"/serial-*.txt; do echo "--- $f"; tail -c 1500 "$f" | tr -d '\r'; done; exit 1; }
trap 'sudo pkill -F "$W/pid" 2>/dev/null; for l in $(sudo losetup -j "$W/copy.raw" -O NAME -n; sudo losetup -j "$W/boot.raw" -O NAME -n); do sudo losetup -d "$l"; done; sudo rm -rf "$W"' EXIT
OLD=192.0.2.10; MAC=52:54:00:ab:cd:ef
S="ssh -i $W/key -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=5 -p $P root@127.0.0.1"
vm(){ qemu-system-x86_64 -enable-kvm -cpu host -smp 2 -m 1536 -display none -daemonize -pidfile "$W/pid" "$@" || fail "qemu"; }
off(){ kill "$(cat "$W/pid")" 2>/dev/null; while kill -0 "$(cat "$W/pid" 2>/dev/null)" 2>/dev/null; do sleep .1; done; rm -f "$W/pid"; }

ssh-keygen -q -t ed25519 -N '' -f "$W/key"; curl -fsSL --retry 3 -o "$W/image" "$URL" || fail "no image"
qemu-img convert -O raw "$W/image" "$W/old.raw"; rm "$W/image"; truncate -s 6G "$W/old.raw"
printf 'instance-id: old\nlocal-hostname: old-server\n' > "$W/meta-data"
printf '#cloud-config\ndisable_root: false\nusers:\n  - name: root\n    ssh_authorized_keys: ["%s"]\n' "$(cat "$W/key.pub")" > "$W/user-data"
mkfs.vfat -n CIDATA -C "$W/seed.img" 1024 > /dev/null; mcopy -i "$W/seed.img" "$W/meta-data" "$W/user-data" ::
vm -machine q35 -serial "file:$O/serial-old.txt" -drive if=none,id=d,file="$W/old.raw",format=raw,cache=unsafe -device ide-hd,drive=d,bus=ide.0,bootindex=1 \
  -drive if=none,id=s,file="$W/seed.img",format=raw -device ide-hd,drive=s,bus=ide.1 \
  -netdev "user,id=n,net=192.0.2.0/24,host=192.0.2.2,dns=192.0.2.3,dhcpstart=$OLD,hostfwd=tcp:127.0.0.1:$P-$OLD:22" -device e1000e,netdev=n,mac=$MAC,bus=pcie.0,addr=7
for _ in $(seq 120); do $S true 2>/dev/null && break; sleep 1; done
$S bash -s "$D" "$OLD" "$MAC" > "$O/prepare.txt" 2>&1 < "$H/stubborn.sh" || { tail -20 "$O/prepare.txt"; fail "making the server stubborn"; }
# Runs for a while before it opens its port, as a big program does that comes from a disk that was never read.
$S 'printf "[Service]\nExecStart=/bin/sh -c \"sleep 7; exec python3 -m http.server 3002\"\n[Install]\nWantedBy=multi-user.target\n" > /etc/systemd/system/late.service; systemctl daemon-reload
  systemctl enable -q --now late.service; for _ in $(seq 40); do ss -ltn | grep -q :3002 && exit; sleep .5; done; exit 1' || fail "the late service"
# Cards get their names late, which is a matter of chance otherwise. Debian's own scripts wait for that anyway.
[ "$D" = debian-12 ] || $S 'mkdir -p /etc/systemd/system/systemd-udev-trigger.service.d; printf "[Service]\nExecStartPre=/bin/sleep 3\n" > /etc/systemd/system/systemd-udev-trigger.service.d/late.conf' || fail "late names"
grep -E '^card|virtio_blk' "$O/prepare.txt" | sed "s/^/$D:       /"
$S 'cat > /dev/shm/fitter; chmod 700 /dev/shm/fitter; /dev/shm/fitter look; rm /dev/shm/fitter' < "$BIN/touchdown-fitter" > "$O/seen.txt" || fail "looking at the server"
jq -e .facts "$O/seen.txt" > "$O/old.json" || fail "no facts"
say "the old server: $(jq -r '"\(.system), \(.kernel), UEFI \(.efi), \(.card.name) \(.card.addresses[0]), state \(.state), \(.units|length) units, \(.ports|length) ports"' "$O/old.json")"
KEYS=$($S 'cat /etc/ssh/ssh_host_ed25519_key.pub'); $S 'sync; systemctl poweroff' ; for _ in $(seq 60); do kill -0 "$(cat "$W/pid" 2>/dev/null)" 2>/dev/null || break; sleep .5; done; off
sum=$(sha256sum < "$W/old.raw")

order(){ jq -c --argjson bare "$1" '{facts: ., disk: "sda", bare: $bare, report: true, checks: ["test -s /srv/shop/index.html"], fixes: ["echo fixed > /srv/shop/fixed"]}' "$O/old.json" > "$W/order.json"; }
loop(){ sudo losetup -fP --show "$1"; }
fitter(){ sudo flock /var/lock/fit "$BIN/touchdown-fitter" "$@" < "$W/order.json"; } # one at a time, as on Virtax, where each move has a machine for this
copy(){ rm -f "$W/copy.raw"; cp --sparse=always --reflink=auto "$W/old.raw" "$W/copy.raw"; }
fly(){ # name, more words for qemu: starts a machine from boot.raw
  cp /usr/share/OVMF/OVMF_VARS_4M.fd "$W/vars.fd"; : > "$O/serial-$1.txt"
  vm -machine q35 -serial "file:$O/serial-$1.txt" -monitor "unix:$W/monitor,server,nowait" -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file="$W/vars.fd" \
    -drive if=none,id=b,file="$W/boot.raw",format=raw -device virtio-blk-pci,drive=b,serial=boot,bootindex=0 -drive if=none,id=r,file="$W/copy.raw",format=raw,cache=unsafe -device pcie-root-port,id=hot,chassis=1,slot=1 \
    -netdev "user,id=n,net=10.64.0.0/16,restrict=on,hostfwd=tcp:127.0.0.1:$P-:22,hostfwd=tcp:127.0.0.1:$((P + 1))-:8080" -device virtio-net-pci,netdev=n,mac=52:54:00:99:99:99,addr=9 "${@:2}"; }
heard(){ # name, seconds: waits until the copy has said what it is
  for _ in $(seq "$2"); do "$BIN/touchdown-fitter" compare "$O/old.json" "$O/serial-$1.txt" > "$O/found-$1.json" 2>/dev/null; grep -q '"compared"' "$O/found-$1.json" && return; sleep 1; done; }
# With a place in the order to start from, as QEMU's firmware sees no other disks when the machine starts again.
plug(){ python3 -c 'import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.recv(999); s.sendall(b"device_add virtio-blk-pci,drive=r,serial=root,bus=hot,bootindex=1\n"); import time; time.sleep(.3); print(s.recv(999).decode())' "$W/monitor" > "$O/monitor.txt" 2>&1; }

copy; L=$(loop "$W/copy.raw"); order true; fitter fit "$L" > "$O/fitted-bare.json" || fail "bare: $(cat "$O/fitted-bare.json")"; sudo losetup -d "$L"
cp "$BIN/touchdown-boot.img" "$W/boot.raw"; truncate -s 512M "$W/boot.raw"
fly bare -device virtio-blk-pci,drive=r,serial=root,bootindex=1; heard bare 150
why=$(jq -r '.found[0].what // empty' "$O/found-bare.json"); [ -n "$why" ] || why=$(tr -d '\r' < "$O/serial-bare.txt" | sed 's/\x1b\[[0-9;?]*[a-zA-Z]//g' | grep -aE 'Dropping to a shell' | tail -1)
[[ $why == *"emergency mode: /data wants the disk"* || $why == *"does not exist"* ]] && ok "without the fitter it does not start: $why" || fail "without the fitter it does something else: $why $(cat "$O/found-bare.json")"; off

order false
for i in 1 2; do # the second time as for a second rehearsal, with the images that the first one made
  copy; L=$(loop "$W/copy.raw"); cp "$BIN/touchdown-boot.img" "$W/boot.raw"; truncate -s 512M "$W/boot.raw"; B=$(loop "$W/boot.raw")
  fitter prepare "$L" "$B" > "$O/prepared-$i.json" || fail "preparing: $(cat "$O/prepared-$i.json")"; sudo losetup -d "$L" "$B"; done
say "      prepared in $(jq -r '.seconds*10|round/10' "$O/prepared-1.json") s, and again in $(jq -r '.seconds*10|round/10' "$O/prepared-2.json") s:"; jq -r '.changes[]' "$O/prepared-2.json" | sed "s/^/$D:         /" | tee -a "$R"
[ "$(jq -c .changes "$O/prepared-1.json")" = "$(jq -c .changes "$O/prepared-2.json")" ] || fail "the second time it changed other things"
copy; fly fitted; t=$(date +%s%N)
for _ in $(seq 600); do "$BIN/touchdown-fitter" compare "$O/old.json" "$O/serial-fitted.txt" 2>&1 | grep -q '"heard":\[.*"waiting"' && break; sleep .1; done; W1=$((($(date +%s%N) - t) / 1000000))
say "      the server's kernel waits for its disk $((W1 / 100))/10 s after the machine was asked for"; plug; t=$(date +%s%N); heard fitted 150; T=$((($(date +%s%N) - t) / 1000000))
grep -q '"compared"' "$O/found-fitted.json" || fail "the fitted copy says nothing"
[ "$(jq -r '[.before[]|select(.event=="fitted")|.changes]|.[0]' "$O/found-fitted.json")" = "$(jq '.changes|length' "$O/prepared-2.json")" ] && ok "with the disk plugged in it was fitted in $(jq -r '[.before[]|select(.event=="fitted")|.seconds*100|round/100]|.[0]' "$O/found-fitted.json") s, with the same changes" || fail "fitting on arrival: $(jq -c .before "$O/found-fitted.json")"
W=$(jq -c '[.before[]|select(.event=="warmed")][0]' "$O/found-fitted.json"); [ "$(jq '.mib * 10 > .of * 7 or .seconds > 19' <<< "$W")" = true ] && ok "it used $(jq -r '"\(.mib) of its \(.of) MiB of free memory once in \(.seconds*10|round/10) s"' <<< "$W") before that" || fail "it did not warm its memory: $W"
say "      it spoke $((T / 1000)) s after it got its disk: $(jq -r '.facts|"UEFI \(.efi), \(.card.name) \(.card.addresses[0]), state \(.state)"' "$O/found-fitted.json"), and found:"
jq -r '.found[]|(if .bad then "bad   " else "note  " end)+.what' "$O/found-fitted.json" | sed "s/^/$D:         /" | tee -a "$R"
bad=$(jq -r '[.found[]|select(.bad)|.what]|sort|join("|")' "$O/found-fitted.json")
[[ $(jq '[.found[]|select(.bad)]|length' "$O/found-fitted.json") = 2 && $bad == *"port 3000: python3 was started by hand"* && $bad == *"worker.service was started by hand"* ]] || fail "it should lack just the two things that were started by hand"
jq -e '.facts.ports[]|select(.port == 3002)' "$O/found-fitted.json" > /dev/null || fail "it did not wait for the service that opens its port late"
ok "all is there but the two things that somebody started by hand, and it says so. It waited for a port that opens 7 s after its program starts"
[ "$(jq '.facts.chain|length' "$O/found-fitted.json")" -gt 0 ] && ok "it waited longest for $(jq -r '.facts.chain|map("\(.name) \(.seconds*10|round/10) s")|join(", ")' "$O/found-fitted.json")" || fail "it does not say what it waited for"
[ "$(jq -r .facts.card.name "$O/found-fitted.json")" = "$(jq -r .card.name "$O/old.json")" ] && ok "the card kept its name" || fail "the card has another name"
[ "$(curl -s -m 5 "http://127.0.0.1:$((P + 1))/")" = "the shop is open" ] && ok "the shop, which waits on the old address only, answers on the new one" || fail "the shop does not answer: $($S 'ip a; nft list ruleset; iptables -t nat -S; systemctl status touchdown-redirect-0' 2>&1 | tail -40)"
[ "$($S 'cat /etc/ssh/ssh_host_ed25519_key.pub')" = "$KEYS" ] && ok "it is still the same server to those who know its keys" || fail "it has other keys: $($S 'cat /etc/ssh/ssh_host_ed25519_key.pub' 2>&1)"
for _ in $(seq 60); do $S '[ -e /etc/touchdown/fitter ]' 2>/dev/null || break; sleep 1; done # it goes on saying what it sees for a while
[ "$($S 'cat /srv/shop/fixed; ls -d /etc/touchdown/fitted; ls /etc/touchdown/fitter /etc/systemd/system/touchdown-report.service 2>/dev/null' | tr '\n' ' ')" = "fixed /etc/touchdown/fitted " ] && ok "the user's fix is made, and the fitter is gone from it" || fail "what is left there: $($S 'ls -la /etc/touchdown')"
$S 'systemctl reboot' 2>/dev/null; sleep 5; for _ in $(seq 90); do $S true 2>/dev/null && break; sleep 1; done
[[ $($S 'cat /proc/cmdline') != *rdinit* ]] && [ "$(curl -s -m 5 "http://127.0.0.1:$((P + 1))/")" = "the shop is open" ] && ok "started again, it comes up by its own boot menu, and the shop is open" || fail "after a restart: $($S 'cat /proc/cmdline; systemctl --failed' 2>&1)"
if [ "$D" = ubuntu-24.04 ]; then # to see that the test would find it
  $S 'rm -r /etc/systemd/system/systemd-networkd.service.d; sync; systemctl reboot' 2>/dev/null; sleep 5; for _ in $(seq 40); do $S true 2>/dev/null && break; sleep 1; done
  $S true 2>/dev/null && say "note  networkd finds a card here even if it gets its name late" || ok "without the wait for the card's name there is no network 45 s after a start"; fi
[ "$(sha256sum < "$W/old.raw")" = "$sum" ] && ok "the old disk was not touched" || fail "the old disk was changed"
say "PASSED"

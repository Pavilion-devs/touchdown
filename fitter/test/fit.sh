#!/usr/bin/env bash
# Fits the disk of a stubborn server, and starts it on other hardware, as Virtax has it: UEFI, virtio, another card.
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
trap 'sudo pkill -F "$W/pid" 2>/dev/null; for l in $(sudo losetup -j "$W/copy.raw" -O NAME -n); do sudo losetup -d "$l"; done; sudo rm -rf "$W"' EXIT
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
grep -E '^card|virtio_blk' "$O/prepare.txt" | sed "s/^/$D:       /"
$S 'cat > /dev/shm/fitter; chmod 700 /dev/shm/fitter; /dev/shm/fitter look; rm /dev/shm/fitter' < "$BIN/touchdown-fitter" > "$O/seen.txt" || fail "looking at the server"
jq -e .facts "$O/seen.txt" > "$O/old.json" || fail "no facts"
say "the old server: $(jq -r '"\(.system), \(.kernel), UEFI \(.efi), \(.card.name) \(.card.addresses[0]), state \(.state), \(.units|length) units, \(.ports|length) ports"' "$O/old.json")"
KEYS=$($S 'cat /etc/ssh/ssh_host_ed25519_key.pub'); $S 'sync; systemctl poweroff' ; for _ in $(seq 60); do kill -0 "$(cat "$W/pid" 2>/dev/null)" 2>/dev/null || break; sleep .5; done; off
sum=$(sha256sum < "$W/old.raw")

try(){ # name, true to change nothing but what makes it start: fits a copy, starts it and reads what it says
  cp --sparse=always --reflink=auto "$W/old.raw" "$W/copy.raw"; L=$(sudo losetup -fP --show "$W/copy.raw")
  jq -c --argjson bare "$2" '{facts: ., disk: "sda", bare: $bare, report: true, checks: ["test -s /srv/shop/index.html"], fixes: []}' "$O/old.json" > "$W/order.json"
  # One at a time, as on Virtax, where each move has a machine for this.
  sudo flock /var/lock/fit "$BIN/touchdown-fitter" fit "$L" < "$W/order.json" > "$O/fitted-$1.json" || fail "$1: $(cat "$O/fitted-$1.json")"
  sudo losetup -d "$L"; cp "$BIN/touchdown-boot.img" "$W/boot.raw"; truncate -s 48M "$W/boot.raw"; cp /usr/share/OVMF/OVMF_VARS_4M.fd "$W/vars.fd"; : > "$O/serial-$1.txt"; t=$(date +%s%N)
  vm -machine q35 -serial "file:$O/serial-$1.txt" -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file="$W/vars.fd" \
    -drive if=none,id=b,file="$W/boot.raw",format=raw -device virtio-blk-pci,drive=b,serial=boot,bootindex=0 -drive if=none,id=r,file="$W/copy.raw",format=raw,cache=unsafe -device virtio-blk-pci,drive=r,serial=root,bootindex=1 \
    -netdev "user,id=n,net=10.64.0.0/16,restrict=on,hostfwd=tcp:127.0.0.1:$P-:22,hostfwd=tcp:127.0.0.1:$((P + 1))-:8080" -device virtio-net-pci,netdev=n,mac=52:54:00:99:99:99,addr=9
  for _ in $(seq "$3"); do "$BIN/touchdown-fitter" compare "$O/old.json" "$O/serial-$1.txt" > "$O/found-$1.json" 2>/dev/null; grep -q '"compared"' "$O/found-$1.json" && break; sleep 1; done
  T=$((($(date +%s%N) - t) / 1000000)); }

try bare true 150
why=$(jq -r '.found[0].what // empty' "$O/found-bare.json"); [ -n "$why" ] || why=$(tr -d '\r' < "$O/serial-bare.txt" | sed 's/\x1b\[[0-9;?]*[a-zA-Z]//g' | grep -aE 'Dropping to a shell' | tail -1)
[[ $why == *"emergency mode: /data wants the disk"* || $why == *"does not exist"* ]] && ok "without the fitter it does not start: $why" || fail "without the fitter it does something else: $why $(cat "$O/found-bare.json")"; off

try fitted false 150
say "      fitted in $(jq -r '.seconds*10|round/10' "$O/fitted-fitted.json") s:"; jq -r '.changes[]' "$O/fitted-fitted.json" | sed "s/^/$D:         /" | tee -a "$R"
grep -q '"compared"' "$O/found-fitted.json" || fail "the fitted copy says nothing"
say "      it spoke $((T / 1000)) s after its start: $(jq -r '.facts|"UEFI \(.efi), \(.card.name) \(.card.addresses[0]), state \(.state)"' "$O/found-fitted.json"), and found:"
jq -r '.found[]|(if .bad then "bad   " else "note  " end)+.what' "$O/found-fitted.json" | sed "s/^/$D:         /" | tee -a "$R"
bad=$(jq -r '[.found[]|select(.bad)|.what]|sort|join("|")' "$O/found-fitted.json")
[[ $(jq '[.found[]|select(.bad)]|length' "$O/found-fitted.json") = 2 && $bad == *"port 3000: python3 was started by hand"* && $bad == *"worker.service was started by hand"* ]] || fail "it should lack just the two things that were started by hand"
ok "all is there but the two things that somebody started by hand, and it says so"
[ "$(jq -r .facts.card.name "$O/found-fitted.json")" = "$(jq -r .card.name "$O/old.json")" ] && ok "the card kept its name" || fail "the card has another name"
[ "$(curl -s -m 5 "http://127.0.0.1:$((P + 1))/")" = "the shop is open" ] && ok "the shop, which waits on the old address only, answers on the new one" || fail "the shop does not answer: $($S 'ip a; nft list ruleset; iptables -t nat -S; systemctl status touchdown-redirect-0' 2>&1 | tail -40)"
[ "$($S 'cat /etc/ssh/ssh_host_ed25519_key.pub')" = "$KEYS" ] && ok "it is still the same server to those who know its keys" || fail "it has other keys: $($S 'cat /etc/ssh/ssh_host_ed25519_key.pub' 2>&1)"
[ "$(sha256sum < "$W/old.raw")" = "$sum" ] && ok "the old disk was not touched" || fail "the old disk was changed"
say "PASSED"

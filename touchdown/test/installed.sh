#!/usr/bin/env bash
# Makes a server as Ubuntu's own installer does when nobody chooses anything: with LVM, and a partition of its own for /boot.
#   installed.sh OUT       needs KVM, qemu, mtools, dosfstools and xorriso, 12 GB of room, and about ten minutes
# Only what the installer tells cloud-init is taken back, so that a test can give the server a key and a network as it does
# with the images for clouds.
set -euo pipefail
for tool in xorriso mcopy mkfs.vfat qemu-system-x86_64 qemu-img; do command -v "$tool" > /dev/null || { echo "      $tool is missing, and without it no server can be installed"; exit 1; }; done
OUT=$(realpath "$1"); FROM=${FROM:-https://releases.ubuntu.com/24.04}; W=$(mktemp -d /var/tmp/td.XXXX)
trap 'rm -rf "$W"' EXIT; cd "$W"; began=$(date +%s)
curl -fsSL --retry 3 "$FROM/SHA256SUMS" | grep 'live-server-amd64.iso$' | tail -1 > sum; name=$(cut -c67- sum)
curl -fsSL --retry 3 -o "$name" "$FROM/$name"; sha256sum -c --quiet sum; echo "      $name after $(($(date +%s) - began)) s"
xorriso -osirrox on -indev "$name" -extract /casper/vmlinuz vmlinuz -extract /casper/initrd initrd 2> /dev/null; chmod u+w vmlinuz initrd
cat > user-data <<N
#cloud-config
autoinstall:
  version: 1
  refresh-installer: {update: false}
  identity: {hostname: old-server, username: somebody, password: "$(openssl passwd -6 "$(head -c 18 /dev/urandom | base64)")"}
  ssh: {install-server: true}
  storage: {layout: {name: lvm}}
  late-commands:
    - rm -f /target/etc/cloud/cloud.cfg.d/99-installer.cfg /target/etc/cloud/cloud.cfg.d/90-installer-network.cfg /target/etc/netplan/*.yaml
  shutdown: poweroff
N
echo 'instance-id: installer' > meta-data
mkfs.vfat -n CIDATA -C seed.img 1024 > /dev/null; mcopy -i seed.img meta-data user-data ::
truncate -s 16G disk.raw
timeout 2400 qemu-system-x86_64 -enable-kvm -cpu host -smp 4 -m 4096 -display none -serial "file:$OUT.txt" -no-reboot \
  -kernel vmlinuz -initrd initrd -append "autoinstall console=ttyS0 ---" -cdrom "$name" \
  -drive if=virtio,file=disk.raw,format=raw,cache=unsafe,discard=unmap -drive if=virtio,file=seed.img,format=raw,readonly=on -nic user,model=virtio-net-pci
# Not as a device, as this machine's own LVM would take hold of it.
parts=$(sfdisk --json disk.raw | python3 -c '
import json, sys
disk = open("disk.raw", "rb")
for part in json.load(sys.stdin)["partitiontable"]["partitions"]:
    disk.seek(part["start"] * 512); head = disk.read(4096)
    print("LVM" if head[512:520] == b"LABELONE" else "ext" if head[1080:1082] == b"\x53\xef" else "other")' | tr '\n' ' ')
[[ $parts == *LVM* ]] || { echo "it did not make a server with LVM, but: $parts"; tail -5 "$OUT.txt"; exit 1; }
qemu-img convert -O qcow2 -c disk.raw "$OUT.part"; mv "$OUT.part" "$OUT"
echo "      installed after $(($(date +%s) - began)) s: $parts"

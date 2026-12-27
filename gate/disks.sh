#!/usr/bin/env bash
# Makes, in $1: server.raw, a BIOS-only Debian 12 server's disk already fitted for Virtax, and two boot disks:
#   chain.raw   GRUB that hands over to the server's own boot menu, on the server's disk
#   kernel.raw  GRUB with the server's kernel beside it, for firmware that does not show GRUB the second disk
set -euo pipefail
H=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1" /mnt/td; cd "$1"; U=https://cloud.debian.org/images/cloud/bookworm/latest; I=debian-12-generic-amd64.qcow2
curl -fsSL --retry 3 -O "$U/$I" -O "$U/SHA512SUMS"; grep " $I\$" SHA512SUMS | sha512sum -c -
qemu-img convert -O raw $I server.raw; rm $I
at(){ sgdisk -i "$2" "$1" | awk '/First sector/{print $3*512}'; }
RO=$(at server.raw 1); EO=$(at server.raw 15)
dd if=/dev/zero of=server.raw bs=1M seek=$((EO/1048576)) count=8 conv=notrunc status=none # no UEFI loader left: BIOS only
M=/mnt/td; mount -o loop,offset="$RO" server.raw $M
# the old server: one card called ens5, an app, some data
rm -rf $M/etc/netplan/*; sed -i '/boot.efi/d' $M/etc/fstab; touch $M/etc/cloud/cloud-init.disabled
ln -sf /dev/null $M/etc/systemd/system/ssh.service # a never-booted image has no host keys
echo "payroll row 48213" > $M/root/marker; echo "hello from the old server" > $M/srv/index.html
W=$M/etc/systemd/system/multi-user.target.wants
printf '[Service]\nExecStart=/usr/bin/python3 -m http.server 8080 --directory /srv\n[Install]\nWantedBy=multi-user.target\n' > $M/etc/systemd/system/app.service
ln -sf /etc/systemd/system/app.service $W/app.service
ln -sf /lib/systemd/system/systemd-networkd.service $W/systemd-networkd.service
# fitting: DHCP, and the new card keeps the old name
printf '[Match]\nName=ens5\n[Network]\nDHCP=yes\n' > $M/etc/systemd/network/20-touchdown.network
printf '[Match]\nDriver=virtio_net\n[Link]\nName=ens5\n' > $M/etc/systemd/network/10-touchdown.link
cat > $M/usr/local/bin/td-report <<'N'
#!/bin/sh
for i in 1 2 3 4 5 6 7 8 9 10 11 12; do ip -br -4 a | grep -qv '^lo' && break; sleep 1; done
echo TD-REPORT; echo "virt: $(systemd-detect-virt) $(cat /sys/class/dmi/id/sys_vendor)"; echo "failed units: $(systemctl --failed --no-legend --plain | wc -l)"
systemctl --failed --no-legend --plain; ip -br -4 a | tr -s ' '; ip r; lsblk -no NAME,SIZE,SERIAL
echo "data: $(cat /root/marker)"; systemd-analyze time 2>&1 | head -1; echo TD-END
N
chmod +x $M/usr/local/bin/td-report
printf '[Unit]\nAfter=multi-user.target\n[Service]\nExecStart=/bin/sh -c "/usr/local/bin/td-report > /run/r; cat /run/r > /dev/ttyS0"\n[Install]\nWantedBy=multi-user.target\n' > $M/etc/systemd/system/td-report.service
ln -sf /etc/systemd/system/td-report.service $W/td-report.service
K=$(ls $M/lib/modules | tail -1); cp $M/boot/vmlinuz-$K vmlinuz; cp $M/boot/initrd.img-$K initrd
ARGS=$(sed -nE 's/^[[:space:]]*linux[[:space:]].* ro (.*)$/\1/p' $M/boot/grub/grub.cfg | head -1); echo "the server starts its kernel with: $ARGS"; umount $M
ROOT=$(blkid -p -s UUID -o value -O "$RO" server.raw)
printf 'insmod part_gpt\ninsmod ext2\necho "touchdown: looking for the server disk"\nls\nsearch --no-floppy --fs-uuid --set=root %s\nset timeout=0\nconfigfile ($root)/boot/grub/grub.cfg\n' "$ROOT" > chain.cfg
printf 'insmod part_gpt\ninsmod fat\nsearch --no-floppy --file /td/vmlinuz --set=root\necho "touchdown: starting the server kernel"\nlinux /td/vmlinuz root=UUID=%s ro %s rdinit=/touchdown-wait\ninitrd /td/initrd /td/wait\nboot\n' "$ROOT" "$ARGS" > kernel.cfg
(T=$(mktemp -d); cd "$T"; install -m 755 "$H/wait.sh" touchdown-wait; echo touchdown-wait | cpio -o -H newc --quiet) > wait
for n in chain kernel; do
  grub-mkstandalone -O x86_64-efi -o BOOTX64.EFI "boot/grub/grub.cfg=$n.cfg"
  truncate -s 160M $n.raw; sgdisk -n1:2048:0 -t1:ef00 $n.raw >/dev/null; truncate -s 158M esp; mkfs.vfat -F32 esp >/dev/null
  mmd -i esp ::EFI ::EFI/BOOT ::td; mcopy -i esp BOOTX64.EFI ::EFI/BOOT/
  if [ $n = kernel ]; then mcopy -i esp vmlinuz initrd wait ::td/; fi
  dd if=esp of=$n.raw bs=1M seek=1 conv=notrunc status=none; rm esp
done
ls -ls ./*.raw

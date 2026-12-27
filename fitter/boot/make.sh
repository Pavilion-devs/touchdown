#!/usr/bin/env bash
# Makes the boot disk that every moved server starts from on Virtax: a GRUB for UEFI that finds the server's disk, and goes on
# to the server's own boot menu there. So it is the same for all servers, whether they started by BIOS or by UEFI before.
# Before a landing there is no such disk yet. Then it starts what the fitter wrote here (`prepare`), which waits for it.
#   make.sh OUT        needs grub-efi-amd64-bin, grub-common, mtools, dosfstools and fdisk
set -euo pipefail
O=$(realpath "$1"); W=$(mktemp -d); trap 'rm -rf "$W"' EXIT; cd "$W"
cat > grub.cfg <<'N'
insmod part_gpt
insmod part_msdos
insmod ext2
insmod fat
insmod lvm
echo "Touchdown: looking for the server's disk"
search --no-floppy --set=root --file /boot/touchdown.cfg
if [ -s ($root)/boot/touchdown.cfg ]; then
  configfile ($root)/boot/touchdown.cfg
fi
# A server with a partition of its own for /boot.
search --no-floppy --set=root --file /touchdown.cfg
if [ -s ($root)/touchdown.cfg ]; then
  configfile ($root)/touchdown.cfg
fi
search --no-floppy --set=root --file /touchdown/start.cfg
if [ -s ($root)/touchdown/start.cfg ]; then
  configfile ($root)/touchdown/start.cfg
fi
echo "Touchdown: there is no disk here that was fitted to start from this one"
sleep 3600
N
grub-mkstandalone -O x86_64-efi --themes= --locales= --fonts= -o BOOTX64.EFI "boot/grub/grub.cfg=grub.cfg"
truncate -s 511M esp; mkfs.vfat -F 32 -n TOUCHDOWN esp > /dev/null
mmd -i esp ::EFI ::EFI/BOOT; mcopy -i esp BOOTX64.EFI ::EFI/BOOT/
truncate -s 512M disk; echo '2048,,ef,*' | sfdisk -q -X dos disk; dd if=esp of=disk bs=1M seek=1 conv=notrunc,sparse status=none
# The rest is empty, and is room for the server's kernel and its start-up image.
python3 - "$O" <<'N'
import sys
disk = open("disk", "rb").read().rstrip(b"\0")
open(sys.argv[1], "wb").write(disk + b"\0" * (-len(disk) % 4096))
N
ls -l "$O"

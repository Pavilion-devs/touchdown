# makes a pretend BIOS-only source server from a stock Debian image, then two replicas: untouched and fitted
set -e
cd /w; Q=/dl/deb12.qcow2
qemu-img convert -O raw $Q source.raw
part(){ sgdisk -i $2 $1 | awk '/First sector/{print $3*512}'; }
RO=$(part source.raw 1); EO=$(part source.raw 15)
dd if=/dev/zero of=source.raw bs=1M seek=$((EO/1048576)) count=8 conv=notrunc status=none   # no UEFI loader: BIOS only
mkdir -p /m; mount -o loop,offset=$RO source.raw /m
printf '[Match]\nName=ens5\n[Network]\nAddress=172.31.7.9/20\nGateway=172.31.0.1\n' > /m/etc/systemd/network/20-static.network
ln -sf /lib/systemd/system/systemd-networkd.service /m/etc/systemd/system/multi-user.target.wants/systemd-networkd.service
ln -sf /dev/null /m/etc/systemd/system/ssh.service
rm -rf /m/etc/netplan/*; sed -i '/boot.efi/d' /m/etc/fstab; echo '/dev/xvdf1 /data ext4 defaults 0 2' >> /m/etc/fstab; mkdir -p /m/data
echo "payroll row 48213" > /m/root/marker; touch /m/etc/cloud/cloud-init.disabled
# a stand-in application, plus the report a rehearsal would read
cat > /m/etc/systemd/system/app.service <<N
[Service]
ExecStart=/usr/bin/python3 -m http.server 8080 --directory /srv
[Install]
WantedBy=multi-user.target
N
echo "hello from the old server" > /m/srv/index.html
ln -sf /etc/systemd/system/app.service /m/etc/systemd/system/multi-user.target.wants/app.service
umount /m; sha256sum source.raw > source.sum
cp --sparse=always source.raw fitted.raw; cp --sparse=always source.raw plain.raw
# --- everything below touches only copies ---
mount -o loop,offset=$RO,ro source.raw /m
V=$(ls /m/lib/modules | tail -1); umount /m
U=$(blkid -p -s UUID -o value -O $RO source.raw); echo "kernel $V root $U"
cat > grub.cfg <<N
insmod part_gpt
insmod ext2
search --no-floppy --fs-uuid --set=root $U
set timeout=0
configfile (\$root)/boot/grub/grub.cfg
N
grub-mkstandalone -O x86_64-efi -o BOOTX64.EFI "boot/grub/grub.cfg=grub.cfg"
truncate -s 160M boot.raw; sgdisk -n1:2048:0 -t1:ef00 boot.raw >/dev/null
truncate -s 158M esp.fat; mkfs.vfat -F32 esp.fat >/dev/null; mmd -i esp.fat ::EFI ::EFI/BOOT; mcopy -i esp.fat BOOTX64.EFI ::EFI/BOOT/
dd if=esp.fat of=boot.raw bs=1M seek=1 conv=notrunc status=none
probe(){ cat > /m/usr/local/bin/td-report <<'N'
#!/bin/sh
for i in 1 2 3 4 5 6 7 8 9 10 11 12; do ip -br -4 a | grep -qv '^lo' && break; sleep 1; done
echo TD-REPORT; echo "failed units: $(systemctl --failed --no-legend --plain | wc -l)"; ip -br -4 a | tr -s ' '; ip r | head -1
echo "data: $(cat /root/marker)"; echo "app: $(python3 -c 'import urllib.request as u;print(u.urlopen("http://127.0.0.1:8080").read().decode().strip())')"; echo "boot: $(systemd-analyze time 2>&1 | head -1)"; echo TD-END
N
chmod +x /m/usr/local/bin/td-report
printf '[Unit]\nAfter=multi-user.target\n[Service]\nType=simple\nExecStart=/bin/sh -c "/usr/local/bin/td-report > /run/r; cat /run/r > /dev/ttyS0"\n[Install]\nWantedBy=multi-user.target\n' > /m/etc/systemd/system/td-report.service
ln -sf /etc/systemd/system/td-report.service /m/etc/systemd/system/multi-user.target.wants/td-report.service; }
mount -o loop,offset=$RO fitted.raw /m; probe
printf '[Match]\nName=ens5\n[Network]\nDHCP=yes\n' > /m/etc/systemd/network/20-static.network      # fixed address -> DHCP
printf '[Match]\nDriver=virtio_net\n[Link]\nName=ens5\n' > /m/etc/systemd/network/10-touchdown.link      # keep the old card name
sed -i -E 's#^(/dev/xvdf1 .*) defaults #\1 defaults,nofail,x-systemd.device-timeout=1s #' /m/etc/fstab; grep xvdf1 /m/etc/fstab; umount /m
mount -o loop,offset=$RO plain.raw /m; probe; umount /m
sha256sum -c source.sum

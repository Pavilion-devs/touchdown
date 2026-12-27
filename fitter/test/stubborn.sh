#!/usr/bin/env bash
# Runs on a server, and makes it hard to move.   stubborn.sh debian-12|ubuntu-22.04|ubuntu-24.04 ADDRESS HARDWARE_ADDRESS
# ADDRESS is the one it has, on a network whose gateway is 192.0.2.2 and whose name server is 192.0.2.3.
set -e; D=$1; OLD=$2; MAC=$3; export DEBIAN_FRONTEND=noninteractive
cloud-init status --wait > /dev/null || true
card=$(ip -o route get 192.0.2.2 | sed 's/.* dev \([^ ]*\).*/\1/'); echo "card $card"
# A fixed address, the way each of them likes it.
rm -f /etc/netplan/*
if [ $D = debian-12 ]; then
  apt-get update -qq; apt-get install -y -qq ifupdown isc-dhcp-client > /dev/null; apt-get purge -y -qq netplan.io > /dev/null
  systemctl disable -q systemd-networkd.service systemd-networkd.socket systemd-networkd-wait-online.service
  printf 'source /etc/network/interfaces.d/*\nauto lo\niface lo inet loopback\n\nallow-hotplug %s\niface %s inet static\n  address %s/24\n  gateway 192.0.2.2\n  dns-nameservers 192.0.2.3\n' $card $card $OLD > /etc/network/interfaces
  systemctl enable -q networking.service
else
  printf 'network:\n  version: 2\n  ethernets:\n    main:\n      match: {macaddress: "%s"}\n      set-name: %s\n      addresses: [%s/24]\n      routes: [{to: default, via: 192.0.2.2}]\n      nameservers: {addresses: [192.0.2.3], search: [corp.example]}\n' $MAC $card $OLD > /etc/netplan/60-fixed.yaml
  chmod 600 /etc/netplan/60-fixed.yaml; netplan generate
fi
# A disk that is long gone, and a start-up image with nothing in it but what this server needs now.
mkdir -p /data; echo 'UUID=0dead000-0000-4000-8000-000000000000 /data ext4 defaults 0 2' >> /etc/fstab
echo MODULES=dep > /etc/initramfs-tools/conf.d/dep; update-initramfs -u; for i in /boot/initrd.img-*; do echo "$i: $(lsinitramfs $i | grep -c virtio_blk.ko) virtio_blk"; done
# Nothing may run from shared memory, as guides to make a server safer say.
echo 'tmpfs /dev/shm tmpfs defaults,nosuid,nodev,noexec 0 0' >> /etc/fstab; mount -o remount,noexec /dev/shm
# A shop that waits on this address only, one thing that somebody started, and one that they forgot to enable.
mkdir -p /srv/shop /srv/hand; echo "the shop is open" > /srv/shop/index.html; echo "SHOP_ADDRESS=$OLD" > /etc/shop.conf
printf '[Unit]\nAfter=network.target\n[Service]\nEnvironmentFile=/etc/shop.conf\nExecStart=/usr/bin/python3 -m http.server 8080 --bind ${SHOP_ADDRESS} --directory /srv/shop\n[Install]\nWantedBy=multi-user.target\n' > /etc/systemd/system/shop.service
printf '[Service]\nExecStart=/bin/sleep 1000000\n[Install]\nWantedBy=multi-user.target\n' > /etc/systemd/system/worker.service
systemctl daemon-reload; systemctl enable -q --now shop.service; systemctl start worker.service
nohup python3 -m http.server 3000 --directory /srv/hand > /dev/null 2>&1 < /dev/null &
sleep 1

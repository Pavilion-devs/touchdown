#!/bin/sh
# The first program of a landing machine. It waits for the server's disk, then lets the server start as it always does.
# It is started by rdinit=, in front of the server's own first program, so it is the same for every distribution.
mkdir -p /proc /sys; mount -t proc proc /proc; mount -t sysfs sys /sys
for m in virtio_pci virtio_blk virtio_net; do modprobe "$m" 2>/dev/null; done
echo "touchdown: waiting for the server disk"
while :; do
  for s in /sys/block/vd*/serial; do
    n=; [ -e "$s" ] && read -r n < "$s"; [ "$n" = root ] && break 2
  done
  sleep 0.02 2>/dev/null || sleep 1
done
echo "touchdown: the server disk is here"
umount /sys; umount /proc; exec /init "$@"

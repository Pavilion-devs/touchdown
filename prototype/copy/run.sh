set -e
mount -t tracefs t /sys/kernel/tracing 2>/dev/null || true; mount -t debugfs d /sys/kernel/debug 2>/dev/null || true
mkdir -p /ram /src /dst; mount -t tmpfs -o size=4g t /ram
for mode in $1; do
  echo "=== $mode"
  rm -f /ram/*; truncate -s 1G /ram/src.img; L=$(losetup -f --show /ram/src.img); mkfs.ext4 -q $L; mount $L /src
  python3 /p/writer.py /src /ram/ack & W=$!; sleep 3
  python3 /p/copy.py $L /src /ram/rep.img $mode || true
  kill $W; wait $W 2>/dev/null || true
  R=$(losetup -f --show /ram/rep.img)
  if mount $R /dst 2>/tmp/m; then echo "replica mounts; last record in it: $(tail -n1 /dst/log | cut -c1-12)"; umount /dst; else echo "replica does not mount: $(cat /tmp/m)"; fi
  e2fsck -fn $R 2>&1 | tail -2; losetup -d $R; umount /src; losetup -d $L
done

# boot.sh NAME: boots replica NAME with the separate boot disk, on emulated x86 with UEFI and virtio only
cd /w; n=$1; rm -f serial-$n.txt; cp /usr/share/OVMF/OVMF_VARS_4M.fd vars-$n.fd; cp boot.raw boot-$n.raw; s=$(date +%s)
timeout ${2:-170} qemu-system-x86_64 -machine q35 -accel tcg,thread=multi -cpu max -smp 4 -m 2048 -display none -monitor none -serial file:serial-$n.txt \
 -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,file=vars-$n.fd \
 -drive if=none,id=b,format=raw,file=boot-$n.raw -device virtio-blk-pci,drive=b,serial=boot,bootindex=0 \
 -drive if=none,id=r,format=raw,file=$n.raw -device virtio-blk-pci,drive=r,serial=root,bootindex=1 -nic user,model=virtio-net-pci &
q=$!; while kill -0 $q 2>/dev/null; do grep -qaE 'TD-END|emergency mode|Press Enter for maintenance' serial-$n.txt 2>/dev/null && break; sleep 1; done
echo "$n: ended after $(( $(date +%s)-s ))s (emulated, so slow)"; kill $q 2>/dev/null; sed -n '/TD-REPORT/,/TD-END/p' serial-$n.txt | tr -d '\r'; grep -aE 'emergency mode|Timed out waiting|Dependency failed|Kernel panic' serial-$n.txt | tr -d '\r' | head -5

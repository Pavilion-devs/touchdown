# leave.py VALUE [BYTES]   takes memory until it holds the page at the physical address 0x80B000, writes VALUE into its first byte,
# or into as many as BYTES says, and lets go. All the rest is zeros.
import mmap, os, struct, sys

PAGE, PIECE, WANTED = 4096, 4 << 20, 0x80B
VALUE, BYTES = int(sys.argv[1]), int((sys.argv[2:] or [1])[0])
open("/proc/self/oom_score_adj", "w").write("1000")
open("/proc/sys/vm/lowmem_reserve_ratio", "w").write("1000000 1000000 1000000")
pagemap = open("/proc/self/pagemap", "rb", buffering=0)
held, text = [], bytes(PIECE)

def free():
    return int(next(l for l in open("/proc/meminfo") if l.startswith("MemFree")).split()[1]) >> 10

def address(piece):
    import ctypes
    return ctypes.addressof(ctypes.c_char.from_buffer(piece))

while free() > 12:
    piece = mmap.mmap(-1, PIECE)
    piece[:] = text
    held.append(piece)
    pagemap.seek(address(piece) // PAGE * 8)
    for number, (entry,) in enumerate(struct.iter_unpack("Q", pagemap.read(PIECE // PAGE * 8))):
        if entry >> 63 and entry & ((1 << 55) - 1) == WANTED:
            piece[number * PAGE:number * PAGE + BYTES] = bytes([VALUE]) * BYTES
            print(f"{VALUE} is in {BYTES} bytes of the page at 0x80B000, after {len(held) * 4} MiB", flush=True)
            os._exit(0)
print(f"the page at 0x80B000 is somebody else's, after {len(held) * 4} MiB", flush=True)
os._exit(1)

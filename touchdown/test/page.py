# The page at the physical address 0x80B000, of which Virtax's firmware believes the first byte when a machine starts itself again.
#   page.py take                 uses nearly all free memory, and says whether that page was among it
#   page.py put VALUE [BYTES]    writes VALUE into its first byte, or into as many as BYTES says. Linux only lets it where it has no use for the page
import ctypes, mmap, os, struct, sys

AT, PAGE, PIECE = 0x80B000, 4096, 4 << 20
if sys.argv[1] == "put":
    value, many = int(sys.argv[2]), int((sys.argv[3:] or [1])[0])
    memory = os.open("/dev/mem", os.O_RDWR | os.O_SYNC)
    os.pwrite(memory, bytes([value]) * many + bytes(PAGE - many), AT)
    now = os.pread(memory, PAGE, AT)
    sys.exit(0 if now == bytes([value]) * many + bytes(PAGE - many) else f"it has {now[:16].hex(' ')}")

open("/proc/self/oom_score_adj", "w").write("1000")
open("/proc/sys/vm/lowmem_reserve_ratio", "w").write("1000000 1000000 1000000")
pagemap, held = open("/proc/self/pagemap", "rb", buffering=0), []
while int(next(l for l in open("/proc/meminfo") if l.startswith("MemFree")).split()[1]) >> 10 > 48:  # with less, the kernel would end this program
    piece = mmap.mmap(-1, PIECE)
    piece[:] = bytes(PIECE)
    held.append(piece)
    pagemap.seek(ctypes.addressof(ctypes.c_char.from_buffer(piece)) // PAGE * 8)
    if any(entry >> 63 and entry & ((1 << 55) - 1) == AT // PAGE for entry, in struct.iter_unpack("Q", pagemap.read(PIECE // PAGE * 8))):
        print(f"taken, after {len(held) * 4} MiB", flush=True)
        os._exit(0)
print(f"not among {len(held) * 4} MiB", flush=True)
os._exit(1)

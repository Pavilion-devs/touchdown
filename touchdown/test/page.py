# The page at the physical address 0x80B000, of which Virtax's firmware believes the first byte when a machine starts itself again.
#   page.py show                 what the kernel says of that page, and what its first bytes are if it has no use for it
#   page.py put VALUE [BYTES]    writes VALUE into its first byte, or into as many as BYTES says. Only where the kernel has no use for it
import os, struct, sys

AT, PAGE = 0x80B000, 4096
FLAGS = {10: "free", 5: "in a list", 7: "slab", 12: "a program's", 20: "no page", 26: "a page table", 32: "reserved"}  # /proc/kpageflags, by their bits
memory = lambda how: os.open("/dev/mem", how | os.O_SYNC)
if sys.argv[1] == "show":
    with open("/proc/kpageflags", "rb", buffering=0) as all:
        all.seek(AT // PAGE * 8)
        flags, = struct.unpack("Q", all.read(8))
    print(", ".join(name for bit, name in FLAGS.items() if flags >> bit & 1) or f"in use, {flags:#x}", end="")
    try:
        print("; it has", os.pread(memory(os.O_RDONLY), 16, AT).hex(" "))
    except PermissionError:
        print("; nobody may look into it")
else:
    value, many = int(sys.argv[2]), int((sys.argv[3:] or [1])[0])
    text = bytes([value]) * many + bytes(PAGE - many)
    os.pwrite(memory(os.O_RDWR), text, AT)
    now = os.pread(memory(os.O_RDONLY), PAGE, AT)
    sys.exit(0 if now == text else f"it has {now[:16].hex(' ')}")

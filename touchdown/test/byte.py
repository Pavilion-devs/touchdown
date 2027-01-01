# Says each second what is in the first bytes of the page at the physical address 0x80B000, and how far PostgreSQL's log is, until the
# first byte is WANTED or SECONDS are over.   byte.py WANTED SECONDS
import struct, subprocess, sys, time

AT, WANTED, UNTIL = 0x80B000, int(sys.argv[1]), time.time() + int(sys.argv[2])

def place(core):  # where the kernel shows that address: its own view of all memory is in there, in pieces
    header = core.read(64)
    first, size, many = struct.unpack_from("<Q", header, 32)[0], *struct.unpack_from("<HH", header, 54)
    for number in range(many):
        core.seek(first + number * size)
        kind, _, offset, _, physical, length = struct.unpack_from("<IIQQQQ", core.read(size))
        if kind == 1 and physical <= AT < physical + length and physical != 2**64 - 1:
            return offset + AT - physical
    sys.exit("the kernel does not show it")

core = open("/proc/kcore", "rb", buffering=0)
at, was = place(core), None
while time.time() < UNTIL:
    core.seek(at)
    page = core.read(16)
    log = subprocess.run(["su", "postgres", "-c", "psql -qAtc 'select pg_current_wal_lsn()'"], capture_output=True, text=True, cwd="/").stdout.strip()
    if page != was or page[0] == WANTED:
        print(f"{page.hex(' ')}   PostgreSQL's log is at {log}", flush=True)
    was = page
    if page[0] == WANTED:
        sys.exit(0)
    time.sleep(1)
sys.exit(1)

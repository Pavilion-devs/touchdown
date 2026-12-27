# send.py HOST:PORT write|hash|patch|find DISK [FILE], or reach URL   blank blocks are not sent
import hashlib, json, os, socket, struct, sys
host, port = sys.argv[1].rsplit(":", 1); do, disk = sys.argv[2:4]; B = 1 << 20
c = socket.create_connection((host, int(port)), timeout=300); f = c.makefile("rwb"); f.write(json.dumps({"do": do, "disk": disk}).encode() + b"\n")
mine = None
if do == "write":
    h = hashlib.sha256(); at = 0
    for b in iter(lambda s=open(sys.argv[4], "rb"): s.read(B), b""):
        h.update(b)
        if b.count(0) != len(b): f.write(struct.pack("<QI", at, len(b)) + b)
        at += len(b)
    f.write(struct.pack("<QI", 0, 0)); mine = h.hexdigest()
if do == "patch": f.write(struct.pack("<QI", 2 << 30, 65536) + os.urandom(65536) + struct.pack("<QI", 0, 0))
f.flush(); a = json.loads(f.readline()); print(json.dumps(a))
if "error" in a or "page" not in a and not a.get("device") or (mine and mine != a["sha256"]): sys.exit("FAILED: the disk on Virtax does not match")

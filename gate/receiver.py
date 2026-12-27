# Runs inside an oci machine on Virtax. One request per connection: a JSON line, then for "write" frames of
# (offset u64, length u32, bytes) ending with length 0. Answers with one JSON line.
import fcntl, glob, hashlib, json, os, socket, struct, time, urllib.request
MiB = 1 << 20
def device(serial):
    for f in glob.glob("/sys/block/vd*/serial"):
        if open(f).read().strip() == serial: return "/dev/" + f.split("/")[3]
def digest(fd, size):
    h = hashlib.sha256(); os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
    for at in range(0, size, MiB): h.update(os.pread(fd, min(MiB, size - at), at))
    return h.hexdigest()
def reach(url, longest): # the page at url, as soon as something answers there
    t = time.time()
    while time.time() - t < longest:
        try: return {"page": urllib.request.urlopen(url, timeout=1).read().decode().strip(), "after_s": round(time.time() - t, 2)}
        except OSError: time.sleep(0.05)
    return {"error": "nothing answers at " + url}
def serve(c):
    f = c.makefile("rwb"); q = json.loads(f.readline())
    if q["do"] == "reach": f.write(json.dumps(reach(q["disk"], 120)).encode() + b"\n"); f.flush(); return
    dev = device(q["disk"]); a = {"device": dev}
    if dev and q["do"] in ("write", "patch", "hash"):
        fd = os.open(dev, os.O_RDWR); size = os.lseek(fd, 0, 2); a["size"] = size; t = time.time()
        if q["do"] == "write":
            a["ext4_on_a_new_disk"] = os.pread(fd, 2, 1024 + 56) == b"\x53\xef"
            fcntl.ioctl(fd, 0x127F, struct.pack("QQ", 0, size)); a["wiped_s"] = round(time.time() - t, 3) # BLKZEROOUT
        if q["do"] in ("write", "patch"):
            n = 0
            while True:
                at, length = struct.unpack("<QI", f.read(12))
                if not length: break
                os.pwrite(fd, f.read(length), at); n += length
            os.fsync(fd); a["bytes"] = n
        if q["do"] != "patch": a["sha256"] = digest(fd, size)
        a["seconds"] = round(time.time() - t, 2); os.close(fd)
    f.write(json.dumps(a).encode() + b"\n"); f.flush()
s = socket.create_server(("0.0.0.0", 9000)); print("receiver up", flush=True)
while True:
    c, _ = s.accept()
    try: serve(c)
    except Exception as e: print("error", repr(e), flush=True); c.sendall(json.dumps({"error": repr(e)}).encode() + b"\n")
    finally: c.close()

"""What a follower's taking over consists of. split.py BINDIR WORKDIR ROUNDS: the same as promote.py, under four conditions; and one traced."""
import os, re, shutil, signal, statistics, subprocess, sys, threading, time
import psycopg2
B, W, N = sys.argv[1], sys.argv[2], int(sys.argv[3]); shutil.rmtree(W, ignore_errors=True); os.makedirs(W)
def run(*a): subprocess.run(a, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
def con(port):
    c = psycopg2.connect(host=W, port=port, dbname="postgres", user="t"); c.autocommit = True; return c
def start(d, port, *more): return subprocess.Popen([f"{B}/postgres", "-D", d, "-p", str(port), "-k", W, "-c", "listen_addresses=", *more], stdout=open(d + ".log", "a"), stderr=subprocess.STDOUT)
def up(port):
    while True:
        try: return con(port)
        except psycopg2.Error: time.sleep(0.002)
f = os.open(f"{W}/probe", os.O_CREAT | os.O_WRONLY); v = []
for i in range(60): os.pwrite(f, b"x" * 8192, i * 8192); t = time.perf_counter(); os.fdatasync(f); v.append((time.perf_counter() - t) * 1e3)
print(f"one write of 8 KiB made safe on this disk: median {statistics.median(v):.2f} ms")
v = []
for i in range(8): os.pwrite(f, os.urandom(1 << 24), 0); t = time.perf_counter(); os.fsync(f); v.append((time.perf_counter() - t) * 1e3)
print(f"16 MiB made safe on this disk: median {statistics.median(v):.1f} ms")
A = f"{W}/a"; run(f"{B}/initdb", "-D", A, "-U", "t", "-A", "trust"); a = start(A, 5501); up(5501).cursor().execute("create table orders (id bigserial primary key, note text)")
def orders():
    k = con(5501).cursor()
    while True: k.execute("insert into orders (note) values (md5(random()::text))"); time.sleep(0.002)
[threading.Thread(target=orders, daemon=True).start() for _ in range(8)]; time.sleep(0.5)
def once(n, how, trace=False):
    port = 5600 + n; d = f"{W}/b{n}"; ram = f"/dev/shm/wal{n}"; run(f"{B}/pg_basebackup", "-h", W, "-p", "5501", "-U", "t", "-D", d, "-R", "-c", "fast", "-X", "stream")
    if how == "log in memory": shutil.rmtree(ram, ignore_errors=True); shutil.move(f"{d}/pg_wal", ram); os.symlink(ram, f"{d}/pg_wal")
    b = start(d, port, *(["-c", "fsync=off"] if how == "nothing made safe" else [])); c = up(port); r = c.cursor(); w = con(port).cursor()
    while True:
        r.execute("select status from pg_stat_wal_receiver"); s = r.fetchone()
        if s and s[0] == "streaming": break
        time.sleep(0.01)
    time.sleep(0.4); tr = None
    if trace:
        who = [p for p in os.listdir("/proc") if p.isdigit() and b"startup" in open(f"/proc/{p}/cmdline", "rb").read() and int(open(f"/proc/{p}/stat").read().split()[3]) == b.pid]
        tr = subprocess.Popen(["sudo", "strace", "-ttt", "-T", "-p", who[0], "-p", str(b.pid), "-o", f"{W}/trace.txt"], stderr=subprocess.DEVNULL); time.sleep(0.8)
    t = time.perf_counter(); r.execute("select pg_promote(false)")
    while True:
        try: w.execute("insert into orders (note) values ('first')"); break
        except psycopg2.Error: time.sleep(0.0002)
    e = (time.perf_counter() - t) * 1e3; b.send_signal(signal.SIGQUIT); b.wait(); tr and tr.wait(); shutil.rmtree(d); shutil.rmtree(ram, ignore_errors=True); return e
n = 0
for how in ("as it is", "log in memory", "nothing made safe"):
    v = []
    for _ in range(N): n += 1; v.append(once(n, how))
    print(f"{how}: median {statistics.median(v):.1f} ms, {min(v):.1f} to {max(v):.1f}", flush=True)
once(99, "as it is", True); subprocess.run(["sudo", "chmod", "644", f"{W}/trace.txt"])
L = [l for l in open(f"{W}/trace.txt") if re.search(r"<(\d+\.\d+)>$", l)]; L = [(float(re.search(r"<(\d+\.\d+)>$", l)[1]), l) for l in L]
print("longest calls while it takes over:"); [print(f"  {s*1e3:6.1f} ms  {re.sub(r'^\d+ +\S+ ', '', l).strip()[:110]}") for s, l in sorted(L, reverse=True)[:14]]
a.send_signal(signal.SIGQUIT); os._exit(0)

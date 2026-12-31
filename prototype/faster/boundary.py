"""How long PostgreSQL needs to take over when the old one's log ends at the edge of a file of it, so that the new one has nothing to copy.
A relay between the two holds the log back, has the old one begin a new file, and lets nothing through that comes after that.
Everything on one machine. boundary.py BINDIR WORKDIR ROUNDS WAY...   WAY: plain, edge (as above), edge0 (and new files are not filled with noughts)"""
import os, shutil, signal, socket, statistics, struct, subprocess, sys, threading, time
import psycopg2
B, W, N, WAYS = sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4:]; os.makedirs(W, exist_ok=True); env = dict(os.environ, LC_ALL="C")
def run(*a): subprocess.run(a, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env)
def con(port): c = psycopg2.connect(host=W, port=port, dbname="postgres", user="t"); c.autocommit = True; return c
def start(d, port, *more): return subprocess.Popen([f"{B}/postgres", "-D", d, "-p", str(port), "-k", W, "-c", "listen_addresses=", *more], stdout=open(f"{W}/{os.path.basename(d)}.log", "a"), stderr=subprocess.STDOUT, env=env)
def up(port):
    while True:
        try: return con(port)
        except psycopg2.Error: time.sleep(0.002)
def lsn(text): a, b = text.split("/"); return int(a, 16) << 32 | int(b, 16)
class Relay:
    def __init__(self, port):
        self.free = threading.Event(); self.free.set(); self.limit = None; self.cut = 0; self.lock = threading.Lock()
        self.s = socket.socket(socket.AF_UNIX); at = f"{W}/r/.s.PGSQL.{port}"; os.makedirs(f"{W}/r", exist_ok=True)
        if os.path.exists(at): os.remove(at)
        self.s.bind(at); self.s.listen(5); threading.Thread(target=self.take, daemon=True).start()
    def take(self):
        while True:
            new, _ = self.s.accept(); old = socket.socket(socket.AF_UNIX); old.connect(f"{W}/.s.PGSQL.5501")
            threading.Thread(target=self.up, args=(new, old), daemon=True).start(); threading.Thread(target=self.down, args=(old, new), daemon=True).start()
    def up(self, a, b):
        try:
            while (d := a.recv(65536)): b.sendall(d)
        except OSError: pass
        for s in (a, b):
            try: s.shutdown(2)
            except OSError: pass
    def down(self, old, new):
        f = old.makefile("rb", 1 << 20)
        try:
            while (h := f.read(5)) and len(h) == 5:
                body = f.read(struct.unpack(">I", h[1:])[0] - 4)
                if h[:1] == b"d" and body[:1] == b"w":
                    self.free.wait()
                    with self.lock:
                        at = struct.unpack(">Q", body[1:9])[0]; more = len(body) - 25
                        if self.limit is not None and at + more > self.limit:
                            self.cut += 1
                            if at >= self.limit: continue
                            body = body[:25 + self.limit - at]
                        new.sendall(h[:1] + struct.pack(">I", len(body) + 4) + body); continue
                new.sendall(h + body)
        except OSError: pass
A = f"{W}/a"; shutil.rmtree(A, ignore_errors=True); run(f"{B}/initdb", "-D", A, "-U", "t", "-A", "trust"); a = start(A, 5501); c = up(5501); c.cursor().execute("create table orders (id bigserial primary key, note text)")
stop = threading.Event(); told = []; quiet = threading.Event()
def orders():
    k = con(5501).cursor()
    while not stop.is_set():
        k.execute("insert into orders (note) values (md5(random()::text)) returning id"); i = k.fetchone()[0]
        if not quiet.is_set(): told.append(i)
        time.sleep(0.002)
[threading.Thread(target=orders, daemon=True).start() for _ in range(8)]; time.sleep(1); rows = {w: [] for w in WAYS}; lost = 0; n = 0
for i in range(N):
    for way in WAYS:
        n += 1; d = f"{W}/b{n}"; shutil.rmtree(d, ignore_errors=True); run(f"{B}/pg_basebackup", "-h", W, "-p", "5501", "-U", "t", "-D", d, "-c", "fast", "-X", "stream")
        open(f"{d}/standby.signal", "w").close(); relay = Relay(5400 + n); more = ["-c", f"primary_conninfo=host={W}/r port={5400 + n} user=t"] + (["-c", "wal_init_zero=off"] if way == "edge0" else [])
        b = start(d, 5600 + n, *more); r = up(5600 + n).cursor(); w = con(5600 + n).cursor(); m = con(5501).cursor()
        while True:
            r.execute("select status from pg_stat_wal_receiver"); s = r.fetchone()
            if s and s[0] == "streaming": break
            time.sleep(0.01)
        time.sleep(0.7); quiet.clear(); before = len(told); t = [time.perf_counter()]; quiet.set(); seen = told[:]
        if way == "plain": m.execute("select pg_current_wal_flush_lsn()"); L = m.fetchone()[0]
        else:
            relay.free.clear(); m.execute("select pg_switch_wal()"); L = m.fetchone()[0]
            # A little of the noughts after it too: PostgreSQL takes a record on only when it has got a byte more than that.
            with relay.lock: relay.limit = lsn(L) + 8
            relay.free.set()
        t.append(time.perf_counter())
        while True:
            r.execute("select pg_last_wal_replay_lsn() >= %s::pg_lsn, pg_last_wal_replay_lsn(), pg_last_wal_receive_lsn()", (L,)); x = r.fetchone()
            if x[0]: break
            if time.perf_counter() - t[-1] > 5: stop.set(); a.send_signal(signal.SIGQUIT); b.send_signal(signal.SIGQUIT); sys.exit(f"{way}: it does not get to {L}: {x}")
        t.append(time.perf_counter()); r.execute("select pg_promote(false)")
        while True:
            try: w.execute("insert into orders (note) values ('first') returning id"); break
            except psycopg2.Error: time.sleep(0.0002)
        t.append(time.perf_counter()); rows[way].append([(y - x) * 1e3 for x, y in zip(t, t[1:])]); w.execute("select id from orders"); there = {x[0] for x in w.fetchall()}; gone = [x for x in seen if x not in there]; lost += len(gone)
        quiet.clear()
        # The new one loses its power right away, and has to come back with all of it, though the rest of the old file never came.
        b.send_signal(signal.SIGKILL); b.wait(); time.sleep(0.3); os.path.exists(f"{d}/postmaster.pid") and os.remove(f"{d}/postmaster.pid"); b = start(d, 5600 + n, *more); w = up(5600 + n).cursor(); w.execute("select id from orders"); there = {x[0] for x in w.fetchall()}
        gone2 = [x for x in seen if x not in there]; w.execute("select count(*) from orders where note = 'first'"); first = w.fetchone()[0]; lost += len(gone2)
        if gone or gone2 or first != 1: print(way, "LOST", len(gone), len(gone2), first)
        b.send_signal(signal.SIGQUIT); b.wait(); log = open(f"{W}/b{n}.log").read(); shutil.rmtree(d)
for way in WAYS:
    print(f"== {way}")
    for name, k in (("its log's end is known", 0), ("the new one has all of it", 1), ("told to lead, until the first order is safe", 2)): v = sorted(x[k] for x in rows[way]); print(f"{name}: median {statistics.median(v):.1f} ms, {v[0]:.1f} to {v[-1]:.1f}")
    v = sorted(sum(x) for x in rows[way]); print(f"together: median {statistics.median(v):.1f} ms, {v[0]:.1f} to {v[-1]:.1f}")
print("orders lost:", lost, "of", len(told)); print(log[-1500:]); stop.set(); a.send_signal(signal.SIGQUIT)

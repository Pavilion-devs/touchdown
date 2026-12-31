"""How long people wait when the new side is already running and follows, and what becomes of their orders. handover.py BINDIR PLACE ONE_WAY_MS ROUNDS
Near is the old server with its address, far is the new one, with a real delay between them. At the change: 1. near passes on nothing more that the old
shop says, 2. and only then asks where the old database's log ends, 3. far waits until it has all of that, leads, and lets its shop go on, which was
held while people already got through to it. Everybody only ever knows near's address."""
import asyncio, collections, json, os, shutil, signal, socket, statistics, subprocess, sys, threading, time
import psycopg2
if sys.argv[1] == "shop":  # shop DSN HOST PORT
    import http.server
    class H(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            c = psycopg2.connect(sys.argv[2])
            try:
                with c, c.cursor() as k: k.execute("insert into orders (note) values (md5(random()::text)) returning id"); n = b"%d" % k.fetchone()[0]
            finally: c.close()
            self.send_response(200); self.send_header("Content-Length", str(len(n))); self.send_header("X-Start", sys.argv[4]); self.end_headers(); self.wfile.write(n)
        def log_message(self, *_): pass
    class T(http.server.ThreadingHTTPServer): request_queue_size = 128
    T((sys.argv[3], int(sys.argv[4])), H).serve_forever()
if sys.argv[1] == "far":  # far DSN SHOP_PID: the part of the new server that waits for the word
    s = socket.create_server(("10.98.7.2", 7100)); c = psycopg2.connect(sys.argv[2]); c.autocommit = True; k = c.cursor(); print("there", flush=True)
    p, _ = s.accept(); L = p.recv(64).decode(); t0 = time.perf_counter()
    while True:
        k.execute("select pg_last_wal_replay_lsn() >= %s::pg_lsn", (L,))
        if k.fetchone()[0]: break
    t1 = time.perf_counter(); k.execute("select pg_promote(false)")
    while True:
        k.execute("select pg_is_in_recovery()")
        if not k.fetchone()[0]: break
        time.sleep(0.0001)
    t2 = time.perf_counter(); os.kill(int(sys.argv[3]), signal.SIGCONT); p.sendall(json.dumps([(t1 - t0) * 1e3, (t2 - t1) * 1e3]).encode()); sys.exit()
B, PLACE, ONE, N = sys.argv[1], sys.argv[2], float(sys.argv[3]), int(sys.argv[4]); W = f"{PLACE}/handover"; shutil.rmtree(W, ignore_errors=True); os.makedirs(W); ME = os.getuid()
def sh(c): subprocess.run(c, shell=True, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
subprocess.run("sudo ip netns del far", shell=True, stderr=subprocess.DEVNULL); time.sleep(0.2)
sh("sudo ip netns add far; sudo ip link add nf0 type veth peer name nf1 netns far; sudo ip addr add 10.98.7.1/24 dev nf0; sudo ip link set nf0 up; sudo ip -n far addr add 10.98.7.2/24 dev nf1; sudo ip -n far link set nf1 up; sudo ip -n far link set lo up")
if ONE: sh(f"sudo tc qdisc add dev nf0 root netem delay {ONE}ms limit 20000; sudo ip netns exec far tc qdisc add dev nf1 root netem delay {ONE}ms limit 20000")
FAR = ["sudo", "ip", "netns", "exec", "far", "setpriv", f"--reuid={ME}", f"--regid={os.getgid()}", "--clear-groups"]
def start(d, port, at, more=(), far=False): return subprocess.Popen([*(FAR if far else []), f"{B}/postgres", "-D", d, "-p", str(port), "-k", W, "-c", f"listen_addresses={at}", *more], stdout=open(d + ".log", "a"), stderr=subprocess.STDOUT)
def up(dsn):
    while True:
        try: c = psycopg2.connect(dsn); c.autocommit = True; return c
        except psycopg2.Error: time.sleep(0.005)
sys.setswitchinterval(0.0002); rows, bad = [], 0
for i in range(N):
    a, b = f"{W}/a{i}", f"{W}/b{i}"; DA, DB = f"host={W} port=5501 dbname=postgres user=t", f"host={W} port=5502 dbname=postgres user=t"
    sh(f"{B}/initdb -N -D {a} -U t -A trust && echo 'host replication t 10.98.7.0/24 trust' >> {a}/pg_hba.conf"); pa = start(a, 5501, "10.98.7.1"); ca = up(DA); ca.cursor().execute("create table orders (id bigserial primary key, note text)")
    sa = subprocess.Popen([sys.executable, __file__, "shop", DA, "127.0.0.1", "7001"], stderr=subprocess.DEVNULL)
    live, target = set(), ("127.0.0.1", 7001)
    async def one(r, w):
        global live
        to = target
        try: r2, w2 = await asyncio.open_connection(*to)
        except OSError: w.transport.abort(); return
        if to != target: w.transport.abort(); w2.transport.abort(); return  # it was being opened at the change
        pair = (to[1], w, w2); live.add(pair)
        async def pipe(x, y):
            try:
                while d := await x.read(65536):
                    if pair not in live: return
                    y.write(d); await y.drain()
            except (OSError, asyncio.CancelledError): pass
            finally:
                try: y.close()
                except Exception: pass
        await asyncio.gather(pipe(r, w2), pipe(r2, w)); live.discard(pair)
    loop = asyncio.new_event_loop()
    async def front(): await asyncio.start_server(one, "127.0.0.1", 7000, backlog=256)
    async def change():  # in one step of the loop, so nothing the old shop says gets through after it
        global target
        t = time.time(); target = ("10.98.7.2", 7002)
        for p in [p for p in live if p[0] == 7001]: live.discard(p); p[1].transport.abort(); p[2].transport.abort()
        return t
    if i == 0: loop0 = loop; th = threading.Thread(target=lambda: (asyncio.set_event_loop(loop), loop.run_until_complete(front()), loop.run_forever()), daemon=True); th.start()
    loop = loop0
    said, stop, troubles = [], threading.Event(), collections.Counter()
    def client():
        import http.client, urllib.request
        while not stop.is_set():
            t = time.time()
            try:
                with urllib.request.urlopen("http://127.0.0.1:7000/", data=b"", timeout=10) as x: n = int(x.read()); said.append((time.time(), x.headers["X-Start"], n, time.time() - t))
            except (OSError, ValueError, http.client.HTTPException) as e: troubles[repr(getattr(e, "reason", e))[:50]] += 1; time.sleep(0.001)
    time.sleep(0.5); cs = [threading.Thread(target=client, daemon=True) for _ in range(8)]; [c.start() for c in cs]
    sh(" ".join([*FAR, f"{B}/pg_basebackup -h 10.98.7.1 -p 5501 -U t -D {b} -R -c fast -X stream"])); pb = start(b, 5502, "", far=True); cb = up(DB); k = cb.cursor()
    for _ in range(500):
        k.execute("select status from pg_stat_wal_receiver"); s = k.fetchone()
        if s and s[0] == "streaming": break
        time.sleep(0.01)
    sb = subprocess.Popen([*FAR, sys.executable, __file__, "shop", DB, "10.98.7.2", "7002"], stderr=subprocess.DEVNULL); time.sleep(0.7)
    pid = subprocess.run(["pgrep", "-f", "^" + sys.executable + ".* 10.98.7.2 7002"], capture_output=True, text=True).stdout.split()[0]; os.kill(int(pid), signal.SIGSTOP)
    far = subprocess.Popen([*FAR, sys.executable, __file__, "far", DB, pid], stdout=subprocess.PIPE); far.stdout.readline(); word = socket.create_connection(("10.98.7.2", 7100)); word.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    ka = ca.cursor(); ka.execute("select 1"); time.sleep(0.8)
    T = asyncio.run_coroutine_threadsafe(change(), loop).result(); ka.execute("select pg_current_wal_flush_lsn()"); word.sendall(ka.fetchone()[0].encode()); parts = json.loads(word.recv(200)); time.sleep(0.6); stop.set(); [c.join(3) for c in cs]
    old, new = [x for x in said if x[1] == "7001"], [x for x in said if x[1] == "7002"]; k.execute("select id from orders"); there = {x[0] for x in k.fetchall()}
    lost = [x[2] for x in old if x[2] not in there]; twice = len(said) - len({x[2] for x in said}); gap = (min(x[0] for x in new) - max(x[0] for x in old)) * 1e3; late = max(x[0] for x in old) > min(x[0] for x in new)
    rows.append((gap, *parts, max(x[3] for x in new) * 1e3)); bad += bool(lost or twice or late)
    if lost or twice or late: print("BAD", len(lost), "lost", twice, "twice", late)
    subprocess.run(["kill", "-9", pid]); [p.send_signal(signal.SIGQUIT) for p in (pa,)]; subprocess.run(["kill", "-QUIT", open(f"{b}/postmaster.pid").readline().strip()]); sa.kill(); pa.wait(); pb.wait(); time.sleep(0.1)
    if i == 0: print("   what clients ran into:", dict(troubles), f"{len(old)} orders before, {len(new)} after")
    shutil.rmtree(a); shutil.rmtree(b)
m = lambda i: f"{statistics.median(r[i] for r in rows):.0f} ({min(r[i] for r in rows):.0f} to {max(r[i] for r in rows):.0f})"
print(f"== {PLACE}, {ONE*2:.0f} ms there and back, {N} times, {bad} bad: nobody got an order for {m(0)} ms. Of that until it had all {m(1)}, until it led {m(2)}. The slowest order after it took {m(3)} ms", flush=True); sh("sudo ip netns del far"); os._exit(0)

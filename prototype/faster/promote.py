"""How long PostgreSQL needs to take over: one that follows the other's log and is told to lead, against one that starts from a copy as after a loss of power.
Everything on one machine, so without the way between two. promote.py BINDIR WORKDIR ROUNDS"""
import os, shutil, signal, statistics, subprocess, sys, threading, time
import psycopg2
B, W, N = sys.argv[1], sys.argv[2], int(sys.argv[3]); os.makedirs(W, exist_ok=True)
env = dict(os.environ, LC_ALL="C")
def run(*a): subprocess.run(a, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env)
def con(port, **k):
    c = psycopg2.connect(host=W, port=port, dbname="postgres", user="t", **k); c.autocommit = True; return c
def start(d, port, *more):
    return subprocess.Popen([f"{B}/postgres", "-D", d, "-p", str(port), "-k", W, "-c", "listen_addresses=", *more], stdout=open(f"{W}/{os.path.basename(d)}.log", "a"), stderr=subprocess.STDOUT, env=env)
def up(port, write=True, step=0.0005):
    while True:
        try:
            c = con(port); c.cursor().execute("insert into orders (note) values ('first')" if write else "select 1"); return c
        except psycopg2.Error: time.sleep(step)
A = f"{W}/a"; shutil.rmtree(A, ignore_errors=True); run(f"{B}/initdb", "-D", A, "-U", "t", "-A", "trust")
a = start(A, 5501); c = up(5501, write=False); c.cursor().execute("create table orders (id bigserial primary key, note text)")
stop = threading.Event()
def orders():
    k = con(5501).cursor()
    while not stop.is_set(): k.execute("insert into orders (note) values (md5(random()::text)) returning id"); time.sleep(0.002)
ts = [threading.Thread(target=orders, daemon=True) for _ in range(8)]; [t.start() for t in ts]
time.sleep(1); rows = []
for i in range(N):
    d = f"{W}/b{i}"; shutil.rmtree(d, ignore_errors=True); run(f"{B}/pg_basebackup", "-h", W, "-p", "5501", "-U", "t", "-D", d, "-R", "-c", "fast", "-X", "stream")
    b = start(d, 5600 + i); r = up(5600 + i, write=False).cursor(); w = con(5600 + i).cursor(); m = con(5501).cursor()
    for _ in range(400):
        r.execute("select status from pg_stat_wal_receiver"); s = r.fetchone()
        if s and s[0] == "streaming": break
        time.sleep(0.01)
    time.sleep(0.5)
    t0 = time.perf_counter(); m.execute("select pg_current_wal_flush_lsn()"); L = m.fetchone()[0]; t1 = time.perf_counter()
    while True:
        r.execute("select pg_last_wal_replay_lsn() >= %s::pg_lsn", (L,))
        if r.fetchone()[0]: break
    t2 = time.perf_counter(); r.execute("select pg_promote(false)")
    while True:
        try: w.execute("insert into orders (note) values ('first') returning id"); break
        except psycopg2.Error: time.sleep(0.0002)
    t3 = time.perf_counter(); rows.append([(t1 - t0) * 1e3, (t2 - t1) * 1e3, (t3 - t2) * 1e3]); b.send_signal(signal.SIGQUIT); b.wait(); 
    if i < N - 1: shutil.rmtree(d)
print("version", subprocess.run([f"{B}/postgres", "--version"], capture_output=True, text=True).stdout.strip())
for name, k in (("ask where its log ends", 0), ("the follower has all of it", 1), ("told to lead, until the first order", 2)):
    v = sorted(x[k] for x in rows); print(f"{name}: median {statistics.median(v):.1f} ms, {v[0]:.1f} to {v[-1]:.1f}")
v = sorted(sum(x) for x in rows); print(f"together: median {statistics.median(v):.1f} ms, {v[0]:.1f} to {v[-1]:.1f}")
stop.set(); time.sleep(0.05)
c.cursor().execute("checkpoint"); a.send_signal(signal.SIGKILL); a.wait(); time.sleep(0.3); os.remove(f"{A}/postmaster.pid"); os.path.exists(f"{W}/.s.PGSQL.5501.lock") and os.remove(f"{W}/.s.PGSQL.5501.lock"); cold = []
for i in range(5):
    d = f"{W}/c{i}"; shutil.rmtree(d, ignore_errors=True); run("cp", "-a", "--reflink=auto", A, d); t = time.perf_counter(); p = start(d, 5700 + i); up(5700 + i); cold.append((time.perf_counter() - t) * 1e3); p.send_signal(signal.SIGQUIT); p.wait(); shutil.rmtree(d)
print(f"started from a copy as after a loss of power: median {statistics.median(cold):.0f} ms, {min(cold):.0f} to {max(cold):.0f}")
print(open(f"{W}/b{N-1}.log").read()[-1500:])

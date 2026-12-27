import os,sys,mmap,time,subprocess,threading,hashlib
dev,mnt,out,track=sys.argv[1],sys.argv[2],sys.argv[3],sys.argv[4]=="track"
C=64<<10; B=1<<20
fd=os.open(dev,os.O_RDONLY|os.O_DIRECT); size=os.lseek(fd,0,2)
rep=os.open(out,os.O_CREAT|os.O_RDWR|os.O_TRUNC); os.ftruncate(rep,size)
st=os.stat(dev); d=(os.major(st.st_rdev)<<20)|os.minor(st.st_rdev)
dirty=set(); lk=threading.Lock(); ev=[0]
prog=f'''BEGIN{{printf("ready\\n");}}
tracepoint:block:block_rq_issue /args.dev=={d}/ {{printf("%llu %u %s\\n",args.sector,args.nr_sector,args.rwbs);}}
tracepoint:block:block_rq_complete /args.dev=={d}/ {{printf("%llu %u %s\\n",args.sector,args.nr_sector,args.rwbs);}}'''
p=subprocess.Popen(["bpftrace","-B","line","-e",prog],stdout=subprocess.PIPE,stderr=open("/tmp/bt.err","w"),text=True,env={**os.environ,"BPFTRACE_PERF_RB_PAGES":"2048"})
ready=threading.Event()
def rd():
    for l in p.stdout:
        if l.startswith("ready"): ready.set(); continue
        f=l.split()
        if len(f)!=3 or not f[0].isdigit() or f[2].startswith("R"): continue
        s,n=int(f[0])*512,int(f[1])*512
        if n==0 or s>=size: continue
        with lk:
            ev[0]+=1; dirty.update(range(s//C,(s+n-1)//C+1))
threading.Thread(target=rd,daemon=True).start()
if not ready.wait(30): print(open("/tmp/bt.err").read()); sys.exit("tracker did not start")
buf=mmap.mmap(-1,B)
def copy(off,n):
    n=min(n,size-off); r=os.preadv(fd,[memoryview(buf)[:n]],off); assert r==n; os.pwrite(rep,buf[:n],off)
t=time.time()
for o in range(0,size,B): copy(o,B)
print(f"bulk copy     {size>>20} MiB in {time.time()-t:.2f}s while the writer ran")
if track:
    for r in range(1,9):
        with lk: now,dirty_=sorted(dirty),dirty.clear()
        t=time.time()
        for c in now: copy(c*C,C)
        print(f"round {r}       {len(now)*C/2**20:7.1f} MiB in {time.time()-t:.3f}s")
        if len(now)*C<(12<<20): break
t0=time.time(); subprocess.check_call(["fsfreeze","-f",mnt])
froze=time.time()-t0
if track:
    seen=-1
    while seen!=ev[0]: seen=ev[0]; time.sleep(.15)     # let the tracker's pipe drain
    with lk: now=sorted(dirty)
    for c in now: copy(c*C,C)
    print(f"final delta   {len(now)*C/2**20:7.1f} MiB; freeze call took {froze*1000:.0f} ms; frozen for {time.time()-t0:.3f}s in all")
ack=int(open("/ram/ack").read())
def h(f):
    m=hashlib.sha256()
    for o in range(0,size,B):
        n=min(B,size-o); os.preadv(f,[memoryview(buf)[:n]],o); m.update(buf[:n])
    return m.hexdigest()
a,b=h(fd),h(rep); print("source ",a[:32]); print("replica",b[:32]); print("BIT-EXACT" if a==b else "DIFFERENT")
subprocess.check_call(["fsfreeze","-u",mnt]); p.terminate()
print("last acknowledged record at the freeze:",ack,"| tracked events:",ev[0],"| tracker stderr:",open("/tmp/bt.err").read().strip()[-200:] or "none")
open("/ram/ack_at_freeze","w").write(str(ack))

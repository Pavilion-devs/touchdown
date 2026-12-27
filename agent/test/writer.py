# keeps an ext4 busy: fsynced log of acknowledged records + random writes + file churn
import os,sys,random,time,hashlib
root,ack=sys.argv[1],sys.argv[2]
log=os.open(f"{root}/log",os.O_CREAT|os.O_WRONLY|os.O_APPEND,0o644)
big=os.open(f"{root}/big",os.O_CREAT|os.O_RDWR,0o644); os.ftruncate(big,200<<20)
a=os.open(ack,os.O_CREAT|os.O_WRONLY,0o644)
n=0
while True:
    n+=1
    os.write(log,b"%012d %s\n"%(n,hashlib.sha256(b"%d"%n).hexdigest()[:19].encode()))
    os.pwrite(big,os.urandom(4096),random.randrange(200*256)*4096)
    if n%7==0:
        p=f"{root}/f{random.randrange(400)}"
        if os.path.exists(p) and random.random()<.4: os.unlink(p)
        else: open(p,"wb").write(os.urandom(random.randrange(1,120000)))
    os.fsync(log)
    if n%20==0: os.fsync(big)
    os.pwrite(a,b"%012d"%n,0)      # acknowledged only after fsync

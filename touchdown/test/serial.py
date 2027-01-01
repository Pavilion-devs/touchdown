# Says over the serial port what a new server says when it is ready, again and again, and measures how long it takes to be out.
# Others write there meanwhile, as at a start: the kernel, and systemd with the login prompt.   serial.py SECONDS none|kernel|login|both
import fcntl, os, random, struct, subprocess, sys, threading, time

SECONDS, NOISE = float(sys.argv[1]), sys.argv[2]
TIOCOUTQ = 0x5411
TEXT = ("\r\n" + "\r\n".join("@probe 01234567 %d/3 89abcdef %s" % (n, "5a" * 96) for n in range(3)) + "\r\n").encode() * 3
until = time.time() + SECONDS
open("/proc/sys/kernel/printk_devkmsg", "w").write("on\n") if NOISE != "none" else None

def kernel():
    with open("/dev/kmsg", "wb", buffering=0) as log:
        while time.time() < until:
            for _ in range(random.randint(1, 6)):
                log.write(b"<1>probe: " + b"k" * random.randint(5, 90))
            time.sleep(random.random() * 0.02)

def login():
    while time.time() < until:
        subprocess.run(["systemctl", "restart", "serial-getty@ttyS0"])
        time.sleep(random.random())

def state():
    irq = [line.split(":")[1].split() for line in open("/proc/interrupts") if "ttyS0" in line]
    port = [line.strip() for line in open("/proc/tty/driver/serial") if line.startswith("0:")]
    return " ".join(irq[0][:os.cpu_count()]) if irq else "no interrupt", port[0] if port else "?"

def waiting(port):
    try:
        return struct.unpack("i", fcntl.ioctl(port, TIOCOUTQ, b"\0" * 4))[0]
    except OSError as why:
        return -why.errno

def drained(port, most):
    began = time.time()
    while (left := waiting(port)) > 0 and time.time() - began < most:
        time.sleep(0.001)
    return left

for noise, runs in ((kernel, NOISE in ("kernel", "both")), (login, NOISE in ("login", "both"))):
    if runs:
        threading.Thread(target=noise, daemon=True).start()

said, hung, stuck, longest = 0, 0, 0, 0.0
while time.time() < until:
    began = time.time()
    try:
        port = os.open("/dev/ttyS0", os.O_WRONLY | os.O_NOCTTY)
        os.write(port, TEXT)
    except OSError:
        hung += 1
        continue
    left = drained(port, 1.5)
    said += 1
    hung += left < 0
    if left > 0:
        stuck += 1
        before = state()
        time.sleep(1)
        print(f"STUCK after {said}: {left} bytes wait, then {waiting(port)}; interrupts {before[0]} then {state()[0]}; {before[1]}", flush=True)
        os.write(port, b"\r\n@probe once more\r\n")
        print(f"   after another write: {drained(port, 1)} wait", flush=True)
        open("/dev/kmsg", "w").write("<1>probe: a line of the kernel's\n")
        print(f"   after a line of the kernel's: {drained(port, 1)} wait", flush=True)
    closing = time.time()
    os.close(port)
    now = time.time()
    if now - closing > 0.5:
        print(f"   closing it took {now - closing:.1f} s", flush=True)
    longest = max(longest, now - began)
    time.sleep(random.random() * 0.01)
print(f"{NOISE}: said {said} times, {hung} times hung up on, {stuck} times stuck, the longest took {longest:.2f} s", flush=True)

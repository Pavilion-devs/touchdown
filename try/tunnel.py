"""A link from the internet to a port of this machine: a quick tunnel by Cloudflare, which needs no account.
tunnel.py CLOUDFLARED PORT   Says the link once it works, and leaves its tunnel open.

A tunnel has a name at once, but the name exists for others only some time after that: mostly within three minutes, but on
30 December 2026 only after ten to thirteen, for all tunnels alike and however many there were.
Whoever asks too early is told that there is no such name, and all who share their name server are told so for a minute, too. So
several are opened, only the name servers that hold the names are asked, and the first one that works is the link."""
import json
import re
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.request

HOW_MANY, LONGEST = 4, 900  # tunnels, and seconds
HOLDERS = ("kevin.ns.cloudflare.com", "marjory.ns.cloudflare.com")


def address(holder, name):
    """The address that this server gives for a name, or none."""
    asked = struct.pack(">HHHHHH", 7, 0, 1, 0, 0, 0) + b"".join(bytes([len(part)]) + part.encode() for part in name.split(".")) + struct.pack(">BHH", 0, 1, 1)
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as line:
        line.settimeout(3)
        try:
            line.sendto(asked, (holder, 53))
            said = line.recv(4096)
        except OSError:
            return None
    # The last of its answers ends with an address, as nothing comes after those.
    return socket.inet_ntoa(said[-4:]) if said[3] & 15 == 0 and struct.unpack(">HH", said[6:10]) > (0, 0) and said[8:10] == b"\0\0" else None


def everybody(name):
    """Whether those know it whom most people ask. By now they do, and were not asked before."""
    for who in ("https://1.1.1.1/dns-query", "https://8.8.8.8/resolve"):
        with urllib.request.urlopen(urllib.request.Request(f"{who}?name={name}&type=A", headers={"accept": "application/dns-json"}), timeout=5) as answer:
            if not json.load(answer).get("Answer"):
                return False
    return True


began, tunnels, names = time.time(), [], {}
for _ in range(HOW_MANY):
    said = tempfile.NamedTemporaryFile("w+", suffix=".txt")
    tunnels.append((subprocess.Popen([sys.argv[1], "tunnel", "--no-autoupdate", "--url", f"http://127.0.0.1:{sys.argv[2]}"], stdin=subprocess.DEVNULL, stdout=said, stderr=said, start_new_session=True), said))
    time.sleep(1)
while time.time() - began < LONGEST:
    time.sleep(2)
    for tunnel, said in tunnels:
        text = open(said.name).read()
        found = re.search(r"https://([a-z0-9-]+\.trycloudflare\.com)", text)
        if not found or "Registered tunnel connection" not in text:
            continue
        name = found[1]
        at = [address(holder, name) for holder in HOLDERS]
        if name not in names:
            names[name] = print(f"{time.time() - began:.0f} s: a tunnel has a name", file=sys.stderr)
        if not all(at):
            continue
        there = subprocess.run(["curl", "-fsS", "-m", "8", "-o", "/dev/null", "--resolve", f"{name}:443:{at[0]}", f"https://{name}/"], capture_output=True, text=True)
        if there.returncode:
            print(f"{time.time() - began:.0f} s: the name exists, but {there.stderr.strip()}", file=sys.stderr)
            continue
        try:
            if not everybody(name):
                print(f"{time.time() - began:.0f} s: it works, but not everybody knows the name", file=sys.stderr)
                time.sleep(20)
                continue
        except OSError as why:
            print(why, file=sys.stderr)
        print(f"{time.time() - began:.0f} s: it works", file=sys.stderr)
        for other, _ in tunnels:
            if other is not tunnel:
                other.terminate()
        sys.exit(print(f"https://{name}"))
for tunnel, said in tunnels:
    tunnel.terminate()
    print(*[line[:300] for line in open(said.name) if " ERR " in line][-3:], file=sys.stderr)
sys.exit(f"no link after {LONGEST} s")

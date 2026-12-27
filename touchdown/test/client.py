"""Orders one thing after the other, and writes down each order that was confirmed: when, by whom, and its number.
client.py OLD_URL FILE [SECONDS]   In FILE is the address of the new server, once it is known. Whoever is silent is left for
the other. With SECONDS it knows only the old address, waits so long for an answer, and writes down what went wrong."""
import sys
import time
import urllib.request

places, at, patience = [sys.argv[1]], 0, float((sys.argv[3:] or ["0.5"])[0])
faithful, first = len(sys.argv) > 3, None
while True:
    if len(places) == 1 and not faithful:
        try:
            places.append(open(sys.argv[2]).read().strip())
        except OSError:
            pass
    began = time.time()
    try:
        with urllib.request.urlopen(places[at % len(places)], data=b"", timeout=patience) as answer:
            number, start = int(answer.read()), answer.headers["X-Start"]
        # Both may answer at the old address, but the old server was the first to.
        first = first or start
        print(f"{time.time():.3f} {'old' if start == first else 'new'} {number}", flush=True)
        if faithful and time.time() - began > 1:
            print(f"# waited {time.time() - began:.1f} s", flush=True)
    except (OSError, ValueError) as why:
        if faithful:
            print(f"# {time.time():.3f} {getattr(why, 'reason', why)!r} after {time.time() - began:.1f} s", flush=True)
        at += 1
        time.sleep(0.01)

"""Orders one thing after the other, and writes down each order that was confirmed: when, by whom, and its number.
client.py OLD_URL FILE   In FILE is the address of the new server, once it is known. Whoever is silent is left for the other."""
import sys
import time
import urllib.request

places, at = [("old", sys.argv[1])], 0
while True:
    if len(places) == 1:
        try:
            places.append(("new", open(sys.argv[2]).read().strip()))
        except OSError:
            pass
    name, url = places[at % len(places)]
    try:
        with urllib.request.urlopen(url, data=b"", timeout=0.5) as answer:
            number = int(answer.read())
        print(f"{time.time():.3f} {name} {number}", flush=True)
    except (OSError, ValueError):
        at += 1
        time.sleep(0.01)

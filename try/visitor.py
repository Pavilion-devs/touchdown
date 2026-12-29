"""Orders for those who look at the page, from where the customers live: they know only the old server's address.
visitor.py URL   Reads a word for each order, and answers `word number start seconds tries when` once a server has confirmed it."""
import concurrent.futures
import sys
import threading
import time
import urllib.request

LONGEST = 25  # seconds that somebody waits
ONE = threading.Lock()


def say(*words):
    """In one piece: `print` writes word by word, and two that end at once would share a line."""
    with ONE:
        print(*words, flush=True)


def order(word):
    began, tries = time.time(), 0
    while time.time() - began < LONGEST:
        tries += 1
        try:
            with urllib.request.urlopen(sys.argv[1], data=b"", timeout=LONGEST) as answer:
                number, start = int(answer.read()), answer.headers["X-Start"]
            return say(word, number, start, f"{time.time() - began:.2f}", tries, time.time())
        except (OSError, ValueError):
            # As a browser does when its connection ends before there is an answer.
            time.sleep(0.05)
    say(word, 0, "-", f"{time.time() - began:.2f}", tries, time.time())


with concurrent.futures.ThreadPoolExecutor(32) as many:
    for line in sys.stdin:
        many.submit(order, line.strip())

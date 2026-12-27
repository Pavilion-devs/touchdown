"""An ssh over a line that breaks at the worst moment: it takes the word to commit across, and nothing ever comes back.
cut.py MARK ssh WORDS...   It breaks once, and leaves the file MARK behind."""
import os
import subprocess
import sys
import threading
import time

mark, command = sys.argv[1], sys.argv[2:]
ssh = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)
broken = False


def back():
    while data := os.read(ssh.stdout.fileno(), 65536):
        while broken:
            time.sleep(1)
        os.write(1, data)
    while broken:
        time.sleep(1)
    os._exit(ssh.wait())


threading.Thread(target=back, daemon=True).start()
while data := os.read(0, 65536):
    if data == b"commit\n" and not os.path.exists(mark):
        broken = True
        open(mark, "w").close()
    view = memoryview(data)
    while view:
        view = view[os.write(ssh.stdin.fileno(), view):]
ssh.stdin.close()
while True:
    time.sleep(1)

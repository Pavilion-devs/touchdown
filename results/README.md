# Tests that ran on our own machines

Most tests run on GitHub, where every run can be looked up. Those here ran on machines at [boxd](https://boxd.sh), as they take
long. The scripts are the same: `agent/test/kills.sh`, `agent/test/live-server.sh` and those in `touchdown/test`.

Each folder is one run: when it began (UTC), where, and which test. `results.txt` is what the test wrote, unchanged, also when it
failed. `rounds.txt` has one line for each kill: what was killed, how long after the landing began, what the user's side heard, and
how the old server says it ended. `words.txt` and `broken.txt` have what a person typed and read, with the seconds; the README and the
site show it, and `clients.txt` beside them has every order that was confirmed meanwhile.

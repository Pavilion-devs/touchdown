# Tests that ran on our own machines

Most tests run on GitHub, where every run can be looked up. Those here ran on machines that we rented: at
[boxd](https://boxd.sh), as they take long, and those with `metal` in their name on a real server at [Cherry Servers](https://www.cherryservers.com),
to see how it goes with no virtual machine under Virtax. The scripts are the same: `agent/test/kills.sh`, `agent/test/live-server.sh` and those in `touchdown/test`.

Each folder is one run: when it began (UTC), where, and which test. `results.txt` is what the test wrote, unchanged, also when it
failed. `rounds.txt` has one line for each kill: what was killed, how long after the landing began, what the user's side heard, and
how the old server says it ended. In folders with `virtax-kills` in their name it says instead which step the landing had just reached,
and which server served in the end. `correction.txt` says what was wrong where `results.txt` alone would mislead. `words.txt` and `broken.txt` have what a person typed and read, with the seconds; the README and the
site show it, and `clients.txt` beside them has every order that was confirmed meanwhile.

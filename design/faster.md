# A shorter pause: what is possible, measured on 30 December

The first half of this page is from 30 December, before anything was built, and is left as it was. Both steps are built now: [how it works](following.md),
and [what came of it, and why we stop there](#where-we-stopped-and-why).
The numbers up to there are from our rented server (Xeon E5-1620 v4, two SATA SSDs as a mirror, on which 16 MiB take 150 ms to be safe).

## Where the 2.4 s go today

| Part | Time |
| - | - |
| Touchdown itself: last blocks, fitting, fence, opening | 0.4 s |
| The new server starts: stands idle, as systemd starts no more mounts after five within a second | 0.7 s, in every start we recorded |
| The new server starts: PostgreSQL | 0.35 s |
| The new server starts: everything else | about 1 s |

## Can it be 30 ms?

**Not as long as the new server starts during the pause.** It has to run before, and follow the old one until the change.

| What was measured | Pause |
| - | - |
| PostgreSQL that follows takes over, without waiting for the disk | 10 ms |
| The same on this server's disks, nothing else going on | 66 ms |
| Model of a whole change, servers 10 ms apart, disk as fast as memory | **29 ms** (26 to 35, 12 times) |
| The same on this server's slow disks | 169 ms (134 to 242, 6 times) |

In the model, two shops and two databases run at once and eight clients order without a break. In the last 30 rounds no order was lost or
given twice. An earlier version lost 5 orders in one round: a connection that was being opened at the moment of the change got past the cut.
The model is not Touchdown: both sides ran on one machine, and there was no new Virtax machine, no fence of the kernel and no kill in it.

A way around those 16 MiB (`prototype/faster/boundary.py`): the old database begins a new file of its log right before the change, so the new one has nothing to
copy. In memory the takeover falls from 7.4 to 1.8 ms. On our rented server's disks nothing is gained: the new one needs 30 instead of 66 ms, but the old one 39 ms
to begin that file, so both ways take about 70 ms (4 times each, nothing else on the disks). It is left out.

So 30 ms takes fast disks and two servers close to each other. On our rented server about 0.1 s is the best to hope for.

What sets the lowest pause: the way between the two servers, once there and back, and the time the new disk needs for 16 MiB, as PostgreSQL
writes its log anew when it takes over.

## How the 0.7 s were found

The first guess was wrong: that the start waits for the partition `/boot/efi`. Without it a landing took 2.4 instead of 2.5 s. The second was
wrong too: drivers for encryption, virtual machines and power. Without each of them the start took as long. Then a small program in the new
server wrote down every 15 ms who worked and who waited, and for more than half a second nobody did either. systemd takes up at most five changes of mounts
a second, and starts no other mount until the second is over. Lifting that limit for the first start: basic system up after 667 instead of 1365 ms
(3 restarts each).

## Two steps

**Step 1: a shorter start. Built, on this branch.** One word on the line by which the new server's kernel is started the first
time lifts that limit from 5 to 30. In three real landings on Debian 12 the start took 1.3 to 1.4 instead of 1.9 to 2.1 s, and the whole pause 1.8, 2.1
and 2.1 instead of 2.3 to 2.5 s. No order was lost. (Those three ran with 100 in place of 30.) 

All 15 tests on GitHub pass with it. It does not help every server. The start alone, in seconds, two runs before and one after:

| Server | Before | With it |
| - | - | - |
| Debian 12 | 2.06, 2.17 | 1.56 |
| Debian 13 | 2.77, 3.08 | 1.80 |
| Ubuntu 26.04 | 5.29, 6.27 | 4.65 |
| Ubuntu 24.04 | 2.32, 3.66 | 2.92 |
| Ubuntu 22.04 | 2.52, 2.85 | 2.83 |
| Debian 12 with Docker | 3.89, 3.93 | 4.60 |
| The company's server | 5.12, 5.54 | 5.65 |

Ubuntu 22.04 probably has a systemd that does not know the word. Docker, the company's server and Ubuntu 24.04 landed in turns on the rented server,
old and new, three times each. The whole pause in seconds:

| Server | Old | New |
| - | - | - |
| Debian 12 with Docker | 4.3, 3.9, 4.5 | 3.6, 3.7, 4.1 |
| The company's server | 4.9, 5.2, 4.8 | 5.0, 4.6, 5.3 |
| Ubuntu 24.04 | 2.7, 3.0, 2.6 | 2.6, 2.7, 2.8 |

So it helps some and slows none that we can see. Still open: a night of kills, which began on 31 December at 18:15 UTC, on Virtax 0.1.29.

**Step 2, only where the data is in PostgreSQL: following.** The new server runs before the change, its PostgreSQL follows the old one, and its
shop is held, with its port open, so that people who come early wait instead of being turned away. The old server says nothing more to anyone;
only then is it asked where its log ends; the new one waits until it has all of that and takes over; the old one is told for good; the new
shop goes on. Every other server lands as today.

## What can go wrong, and what we do about it

| Danger | Answer |
| - | - |
| A file outside the database changes after the copy, such as an upload | Watch every write outside the database during the approach. If there is one, land the way we do today |
| Both servers take orders, as the connection breaks between taking over and telling the old one | The new shop is held until the old server has it in writing. This costs one more way there and back |
| The new database does not take over | Before the old one is told: it goes on. The new one never answered anybody |
| The database confirms orders before they are on the disk (`synchronous_commit=off`), or has tables that are not in its log | The mark that the new one has to have is written to the disk, and with it all that was confirmed before. Tables that are in no log are empty after every landing, as after every crash |
| A program that writes as it starts, and finds a database that only reads | The rehearsal starts it like that first. If it fails, we land the way we do today |

## Stop points

1. Step 1 saves less than 0.5 s of the start in a real landing: leave it out. It saves 0.6 to 0.7 s, so it goes on.
2. Step 2 on two real machines loses or doubles one order: stop, and write down why.
3. By the evening of 1 January every test, a night of kills included, has to pass. Otherwise it stays on this branch.
4. Nothing of this goes into the hand-in after noon on 2 January.

## Where we stopped, and why

*31 December.* With `--follow` it's a bit more than half a second for which nobody is served. In 34 landings on five systems, at GitHub and on our rented server,
Touchdown counted 0.6 s in the middle, and 0.3 s at best. The clients see more of it than Touchdown does: 0.8 s without an order in the middle, and
0.5 s at best. No order was lost, and none was given twice.

By the next morning it was 221 landings, with the final version and those before it. The clients went 0.6 s without an order in the middle at GitHub, and 0.9 s
on the rented server. Still none was lost.

It can be much more on a busy disk. In two landings on the rented server, where the old server, the new one and Virtax share two old SSDs that we kept busy on
purpose, Touchdown counted 2.2 and 2.8 s, and the clients went 2.5 and 4.8 s without an order. In the second, they had also waited 4.8 s for
that disk almost two minutes before the landing. And two landings of Ubuntu 26.04 took 1.0 and 1.4 s, with the first two versions of that evening.

This is where that time goes, and what it would take to be without it:

| Part | Time | Without it |
| - | - | - |
| The fence goes up, and the old server is closed for good before the new one opens | 0.02 s | The connection breaks at that moment, and both servers take orders |
| The old server writes a mark into its log, and the new one shows that it has it | up to 0.05 s | An order that somebody was told is confirmed is missing, and nobody notices |
| The new database takes over: it begins its log anew, 16 MiB, and waits until they are on the disk | 0.06 to 0.20 s | The new server loses its power a minute later, and orders are gone that it had confirmed |
| The other programs start, and Touchdown looks whether all is there that the old server had | 0.14 to 1.15 s | The old server is closed for good, and the shop on the new one does not run |
| The new server can be reached, and Virtax opens it | 0.01 to 0.06 s, and on a busy disk up to 2.2 s | Nobody gets to it |

In the landing that [our video](../TESTS.md#the-landing-in-the-video) shows, the opening took 0.2 s, and Touchdown counted 0.7 s in all.

**30 ms is less than the first, second and last of these take together.** They took 0.04 s at least, and 0.07 s in the middle. They make sure that one server serves,
that only one does, and that it has every order, so none of them can go. Our model of 30 December got to 29 ms because
its disk was memory, it had no fence of the kernel, and nothing in it was a real server.

What could still be shortened is the fourth part. With `--early` a program runs before the landing, and then only the look at everything is left,
about 0.2 s. But such a program runs twice for a while, and one that works through a queue would send the same invoice twice. So somebody who
knows the program has to ask for it, and we never do it by ourselves. And if Touchdown looked after the opening instead of before it, about 0.2 s
would be possible. It would then find out that the shop is missing when there is no way back any more.

So we stop here. From 2.4 s to about half a second a visitor may notice. From there to a tenth nobody would, and it would cost the one promise that this is all about.

Gemini, our second engineer, was asked twice. Before anything was built it said that 30 ms are impossible here without breaking what keeps orders safe.
After it was built we asked what would have to go for 30 ms, and whether it would ever give that up. It said "never" to each check above, and left the early
start to whoever asks for it.

What to know about these numbers:

- They are for a server whose only data is in one PostgreSQL that Debian or Ubuntu set up. Every other server lands the ordinary way, with a pause of 1.7 s and more.
- Open connections end, as in every landing of ours. People connect again, and their request may have to be sent once more.

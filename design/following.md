# Following: a landing without a start in the pause

It is wanted with `touchdown approach … --follow`. Without that word a landing is as it was, but for
one thing that the kills with it showed: if the receiver cannot be reached any more, a landing is given up after ten seconds, and not after two minutes.

On 31 December a landing of Debian 12 on our rented server took 1.7 s, and 1.33 s of that was the new server's start. Here it has started before,
and its database follows the old one. In the pause it only takes over, and starts the programs that use the database.

## What stays as it is

The order of a landing, and with it all that keeps two servers from serving: the old one is fenced, the new one gets the last state and shows that it is
ready, the old one is fenced for good, and only then the new one is opened. Whoever asks how it ended asks the old one, as before.

So the new server never decides anything. It may take over its database as often as it likes: nobody can reach it, and it reaches nobody, until
`touchdown` opens it.

## What is new

1. After a rehearsal that passed there is one more cut. A machine gets that copy and starts it, but only as far as the network and PostgreSQL. All
   else waits: programs, timers and `cron`, as the old server still runs them.
2. The agent holds a connection to the old PostgreSQL with a slot for replication that lasts as long as that connection. So the log is kept for
   the new one, and however the agent ends, nothing of it stays on the old server. The copy has the slot on its disk, and PostgreSQL throws it away as it starts.
3. The new PostgreSQL gets the log by way of the receiver: a second link of the agent to it, with a key of its own, and the new server
   calls the receiver from the inside. The fence lets the agent reach the receiver already, so nothing about the fence changes, and the
   new server opens no port.
4. The agent watches which files are written on the old server from before that cut on. If anything changes that is not PostgreSQL's own, a log or a
   note of the system's own, there is no following, and the landing is of today's kind. The kernel tells of all but two things: what a program writes by
   memory that it shares with a file, and what is written in a container. So both are looked for right before the switch, and also mean a landing of
   today's kind. Those notes are a list in `agent/src/watch.rs`, and it is a narrow one: whatever somebody may have set ends the following, as
   a setting of a snap, or a slot for replication that somebody makes meanwhile. What the programs wrote to `/var/log` since that cut is on
   the old server only. Whoever needs every line of it on the new one lands without `--follow`. The same goes for `/tmp`, which Debian and
   Ubuntu empty at each start.
5. The first start of the new server goes for `touchdown-follow.target`, by a link in `/run` that is gone with the next start. As soon as the
   database answers, the server's own target is back in its place, so nothing of this is left for later.

## The switch

| | Old server | New server |
| - | - | - |
| 1 | The fence is built, proven and written down, as today. Everybody is served | |
| 2 | **The fence goes up. The pause begins** | |
| 3 | writes a mark M into PostgreSQL's log, and so has all before it on the disk. L is where the log ends then | |
| 4 | says M and L | waits until it has all up to L, and takes over. Then it asks what the database really took in, and goes on only if M was in it |
| 5 | | starts all else, as every start of it would |
| 6 | | says that it is ready, and its ports answer |
| 7 | is told to commit, and is fenced for good | |
| 8 | | is opened. **The pause is over** |

Whatever was confirmed to anybody left before the fence was up, so it was in the log before L was asked for, also with `synchronous_commit` off, as the
mark writes out what waits. What the old server still does behind the fence nobody hears of.

The old server's writes are not held in this kind of landing. The watchdog calls it off when the time is up or the agent is gone, as today.

## When it is not possible

It says why, and lands as today: no PostgreSQL that Debian or Ubuntu set up, or more than one; `wal_level` is `minimal`; `full_page_writes` or `fsync` is off;
others follow it or make a copy of it, or it follows another one; it waits for others before it confirms anything; it stores its log elsewhere, as for backups; it has tablespaces in other folders; there are containers;
a file changed, or a program writes to one by memory that it shares with it; the new one is too far behind, or so far that the log for it would take up more than 4 GiB or a quarter of the free disk.

A table that is `UNLOGGED` is empty afterwards, as in every landing, and as after every crash.

Something may change that soon is as it was, such as a file that a job writes once a day. So another copy is made and started after 15 seconds, and
if that ends the same way after 30, and so on up to 10 minutes. Whatever lands meanwhile lands as today. An order that comes while the copy
is cut waits for the cut, which takes a second or so. What was in the way at the first try, such as containers, is not tried again until the next rehearsal.

## Which programs may start before it

What the system starts for itself does: the login, the clock, and services that run once at every start. That
took up to a second of the pause on Ubuntu, and none of it is about what the server is for.

The server's own programs do not, unless somebody who knows them asks for it with `--early SERVICE`. Such a program runs twice for a while, once on
the old server with everybody on it, and once on the new one with nobody on it and a database that can only be read. It keeps its connections to the
database when that takes over, and can write by them from then on. So it is only for a program that does nothing by itself, such as working
through a queue, and keeps nothing that it has read, as that may have changed before the landing.

## How short it can be

Three things are left with every program started before: the fence (0.02 s), taking over (0.06 to 0.2 s on the disks that we had), and opening, which
Virtax writes to its own disk before it answers (0.01 s, and up to 2 s on a disk that another program keeps busy). And Touchdown looks whether all is
there that the old server had, which takes about 0.2 s. That is 0.3 to 0.4 s together, and not 0.03 s. [Why we stop there](faster.md#where-we-stopped-and-why).

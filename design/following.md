# Following: a landing without a start in the pause

Not merged. Branch `measure/faster`, wanted with `touchdown approach … --follow`. Without that word nothing changes.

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
   note of the system's own, there is no following, and the landing is of today's kind.

## The switch

| | Old server | New server |
| - | - | - |
| 1 | The fence is built, proven and written down, as today. Everybody is served | |
| 2 | **The fence goes up. The pause begins** | |
| 3 | writes a mark into PostgreSQL's log, and so has all before it on the disk. L is where the log ends then | |
| 4 | says L | waits until it has all up to L, and takes over |
| 5 | | starts all else, as every start of it would |
| 6 | | says that it is ready, and its ports answer |
| 7 | is told to commit, and is fenced for good | |
| 8 | | is opened. **The pause is over** |

Whatever was confirmed to anybody left before the fence was up, so it was in the log before L was asked for, also with `synchronous_commit` off, as the
mark writes out what waits. What the old server still does behind the fence nobody hears of.

The old server's writes are not held in this kind of landing. The watchdog calls it off when the time is up or the agent is gone, as today.

## When it is not possible

It says why, and lands as today: no PostgreSQL that Debian or Ubuntu set up, or more than one; `wal_level` is `minimal`; `full_page_writes` or `fsync` is off; there
are slots for logical replication or tables outside the log; it is a standby itself; a file changed; the new one is too far behind.

## Not yet

The programs could be started before too, and wait. That would save most of the rest. But they would have read the database before the switch, and some
keep what they read. So that has to be asked for by whoever knows them, and comes after this one, if at all.

# What was hard, and what we did about it

The [README](../README.md) says what Touchdown does. This page is about the problems below that, for anyone who reads the code. If you read only four files:

| File | What it does |
|---|---|
| [`agent/ebpf/src/main.rs`](../agent/ebpf/src/main.rs) | Sees every write to the disk, in the old server's kernel |
| [`agent/src/copier.rs`](../agent/src/copier.rs) | Makes one moment out of a disk that never stands still |
| [`agent/src/copier_tests.rs`](../agent/src/copier_tests.rs) | Writes to that disk at the worst moments |
| [`agent/src/fence.rs`](../agent/src/fence.rs) | Sees to it that the two servers never both serve |

## A landing, step by step

Each step says who serves, and what happens if everything is killed right there.

| Step | The old server | On Virtax | If it all ends here |
|---|---|---|---|
| Wait | Serves | A machine starts from a boot disk of its own, uses all its memory once, and waits without the server's disk (`create_efi`, `machine.console`) | The old server goes on. The machine is removed |
| Hold | Lets nobody in and writes nothing. The last blocks go over | The receiver reads back what it wrote last, and both sides compare the hash of the whole copy | The old server goes on. The watchdog sees to that. After a loss of power it comes back closed, and Touchdown or `settle` opens it |
| Copy | Held | The receiver's disk is copied in an instant (`disk.copy`) and plugged into the waiting machine (`machine.plug`) | The same |
| Start | Held | The fitter changes the copy, and the server starts. It has to have all that it had in the rehearsal, and answer on every port | The same |
| **Commit** | One entry in its kernel turns to *committed*. From here on it never serves again | Nobody can reach the new machine yet | The new server is the one. `settle` asks the old server, and opens the new one |
| Open | Closed for good | The machine is marked as the server, and only then do the public ports lead to it (`machine.update`, `port.point`) | The same |
| Pass on | Leads everyone who still comes to the new server | Its tunnel answers at a public port of its own | The old server does this by itself |

So everything above the commit can be called off, and nothing below it can. Whoever asks later, asks the old server's kernel, as only that knows.

## A disk that is written to all the time cannot just be copied

Its blocks come from different moments. Every copy that starts, also in a rehearsal, begins from one moment at which writes were held and all blocks were there. Before it starts, both sides compare hashes of every 64 KiB.

## The kernel may skip a program that watches it

It does so when an interrupt comes in the middle of one: 506 times in one of our test runs. One missed write is a broken database. So each program is attached three times, the agent first writes a small file and refuses a disk whose kernel does not report that write, and the agent keeps reading the whole disk again to look for a write that nobody told it of.

## Two live copies are worse than none

One entry in the old server's kernel decides, and it takes only the first answer: *committed* or *called off*. The old server lets nobody in from before the last block is sent until the answer is there. An order that arrives late does nothing. The new machine is marked as the server on Virtax before anything can reach it, so whoever cleans up after a crash knows which of the two may have served. After a loss of power in the middle, the old server comes back closed and says that it does not know how it ended. Touchdown knows, as only Touchdown lets people reach the new one, and opens the old one again.

We had that last part wrong until we pulled the plug on a rented server in the middle of a landing. Touchdown had cleaned up on Virtax without asking the old server first, so nobody could tell any more, and a person had to decide.

A review of that repair found something worse that no test had met. Several can be at the fence at once: two landings of one server by mistake, their watchdogs, and whoever asks how it ended. One of them finds no fence and starts to clean up. Its first step is on the disk, which another landing has just begun to hold. So it waits, and goes on when that landing is done, with taking away the fence of a server that has moved. Now one at a time puts a fence in place or takes one away, and each fence says whose it is. Deciding, and letting the server go on, never wait for anybody.

## A held server must never stay held

A watchdog lets it go when the agent dies, even by `kill -9`. It is locked in memory and touches no file, as one write to a held disk would stop it for good.

## A copied server does not start by itself on another platform

Another way to boot, other disks, another network card, another address. The fitter changes that on the copy, never on the old server. One small boot disk for all servers hands over to the server's own boot menu, so its own kernel updates go on working.

## Starting takes long

So the slow parts happen before: the new machine already runs when the old server is held. Its kernel is up, its devices are found, their drivers are there, and the start-up image stands at the line where it mounts the server's disk. This is made from two things that Virtax does well: copying a disk in an instant, and plugging a disk into a running machine.

## Even a fast start is a start

What is left of the pause is mostly the database, which starts like after a loss of power, and the programs after it. So with `--follow` they are up before the landing. After a rehearsal that passed, the new server starts as far as PostgreSQL, and that takes in the log of the old one while people go on ordering. In the pause it only has to take over. [This is how](../design/following.md).

PostgreSQL has had this for years. What is hard is everything around it:

- **The log is only the database.** If any other file changes on the old server, the new one doesn't have that. The agent has the kernel tell it of every file that is written. If one matters, there is no following, and the landing is of the ordinary kind.
- **"Has it all?" must not be a guess.** With the fence up, the old server writes one last mark into its log. The new one takes over, and then looks whether what its database took in goes as far as that mark. If not, the landing is called off and the old server goes on.
- **It mustn't cost the old server anything.** Nothing is set up there. The log is kept by a connection that ends with the agent, however that ends. And if it would take too much of the disk, that ends too.

It's for a server whose only data is in one PostgreSQL. If that isn't so, it says why and lands as without it.

Half a second is left, and we stop there. Somebody at boxd thought that 30 ms might be possible. What makes sure that only one server serves, and that it has every order, takes longer than that by itself. [What would have to go for it, line by line](../design/faster.md#where-we-stopped-and-why).

## A new machine's memory is slow at the first touch

Its host gives it each page only when it is used, and takes back what the machine frees two seconds later. On a slow host an Ubuntu server spent most of its start on that. So the waiting machine writes to all its memory beforehand, and hands none back until its start is over. Handing none back took the pause there, by Touchdown's own count, from [19.3 s](../results/20261227T2047-boxd-pause-ubuntu-24.04/results.txt) to [8.1 s](../results/20261227T2059-boxd-pause-ubuntu-24.04/results.txt), with one landing each.

## A server that restarted itself could not find its way back

We restart every landed server once more, to see that it still starts when Touchdown is gone. On 1 January one of them did not come back. All orders were on it, its landing had been fine, and then [it started 2,400 times in 74 seconds](https://github.com/Pavilion-devs/touchdown/actions/runs/53068505589) and never got as far as Linux.

When a machine on Virtax restarts itself, it keeps what was in its memory. The first thing that runs again is its firmware, and before it has written anything it reads one byte, at 0x80B000. A 1 there means that AMD encrypts this machine's memory, and a 2 that Intel does. Neither is true here, but the firmware believes it, goes astray, and the machine starts over.

Our first answer was wrong. Touchdown used to write ones to all free memory, to get it from the host before the pause, so we took that 1 for the cause, wrote zeros instead, and thought we were done. Then we put one value after another there and counted. With 0, 3 and 255 a server is back within seconds. With a 1 it depends on what else is in its memory: where that was full of ones, as Touchdown left it, [none of four came back](https://github.com/Pavilion-devs/touchdown/actions/runs/53071828487), and with the byte alone nearly all did. With a 2 none ever did. And a 2 is what starts a machine over every 30 ms, as ours had, while a 1 takes ten times as long or hangs. So it had been a 2, and Touchdown never wrote one.

That page is ordinary memory, and Linux gives it to any program. [A second test](../touchdown/test/byte.sh) only has PostgreSQL write, and watches the byte. On one of three servers [there was a 2 in it after 3 GiB](https://github.com/Pavilion-devs/touchdown/actions/runs/53083862134), from the head of a row in a table. We restarted that server, and it started 25,280 times in eleven minutes without coming back.

So this can happen to any machine on Virtax that restarts itself, with or without Touchdown. Stopped and started from outside it always came back, as its memory is new then. Only Virtax or its firmware can put an end to it for all of them, so [we reported it](https://github.com/boxd-sh/virtax/issues/3317). On 0.1.30 it is still the same. Virtax found the same in its code the same morning, and means to let such a machine start over memory that reads as zeros. Touchdown keeps it from the servers that it lands. It tells their Linux to leave those 4 KiB alone, in the boot menu and in the settings from which the server makes its menu again. [The test](../touchdown/test/reboot.sh) asks the kernel about that page and looks into it, restarts the server three times, has it make its boot menu again, and restarts it once more.

A server that landed before 1 January, or any other machine on Virtax with Debian or Ubuntu that starts by GRUB, is safe from it after this and one restart from outside:

```bash
cat > /etc/default/grub.d/zz-touchdown.cfg << 'END'
GRUB_CMDLINE_LINUX="$GRUB_CMDLINE_LINUX "'memmap=4K\$0x80B000'
END
update-grub
```

## One start took thirty seconds longer

Of more than a thousand starts that we measured, [one](https://github.com/Pavilion-devs/touchdown/actions/runs/53066620318) took 32.4 s, and every other one less than 14. All orders were there, but people had waited for half a minute, and nothing was left that says why.

Thirty seconds is how long Linux waits when a program closes a serial port that nothing gets out of. By that port a new server tells Touchdown that it is ready, and nobody is let in before. So we looked there first. [A test](../touchdown/test/stuck.sh) stops the port from the moment the server starts, and Touchdown would not land such a server at all. Now, if nothing has moved there for a fifth of a second, the kernel's own log says it instead, which gets to the same port by another way, and the server lands as any other does.

Whether it was that, we don't know. In 78,000 messages on five systems the port was never stuck by itself. Then we [landed servers again and again](https://github.com/Pavilion-devs/touchdown/actions/runs/53073529929), and after 217 landings with a start of 1.5 to 3.6 s one rehearsal took 95 s. Touchdown did not land that one, as the old server may not be held for so long, and it went on serving. Whether both had the same cause we don't know either. Since then a new server that isn't up after ten seconds says what it is waiting for, and Touchdown keeps that. In [282 more](https://github.com/Pavilion-devs/touchdown/actions/runs/53077156809) [landings](https://github.com/Pavilion-devs/touchdown/actions/runs/53082593566), each with its rehearsal, none was: the slowest start took 8.1 s.

## People who come during the pause would wait far longer than the pause

Their system knocks again after 1, 3, 7 and then 15 seconds. The old server's kernel keeps the first packet of each of them, and sends it on the moment that the new server opens.

## The first packet to the new server can be lost

When the new server opens, the old one says hello to it through the tunnel, and from then on passes people on. If that hello is lost, WireGuard says the next one after five seconds. In [three](https://github.com/Pavilion-devs/touchdown/actions/runs/52540350810) [of our](https://github.com/Pavilion-devs/touchdown/actions/runs/52650760750) [landings](https://github.com/Pavilion-devs/touchdown/actions/runs/52663228046) people waited for that on top of the pause. Nothing had failed, so no test complained. We only saw it because a number in our table had grown.

Now the old server says hello again after half a second, and then after longer and longer times. Until the two have met, it keeps the first packet of whoever comes, and sends them on then. If they haven't met after 7.5 s, it stops waiting and lets people try for themselves. [The test](../agent/test/way-on.sh) throws the first hello away every time.

## A new server must not keep a list that the old one did not have

To send an answer back through the tunnel, the new server has to know which question came by it. We marked connections for that. But a kernel that marks connections keeps a list of all of them, and most servers have none until a firewall or a container needs it. With 1 GiB of memory that list has room for about 8,000, and each connection stays on it for two minutes. In three landings with about 150 new ones a second it was full after 74 to 77 s, and from then on the kernel dropped most of those who came. Of 150 orders a second, [4 to 12 were left in the first of them, and 11 to 51 in the two others](../results/20261230T0319-metal-big-disk/correction.txt).

Every version up to 0.1.1 did that, and our tests passed all the same. They looked at whether orders were lost, and not at how many still came in after some minutes. We found it on a rented real server, where the test with the big disk compares 12 GiB after the landing and then asks one more question, which nobody answered.

Now the new server only keeps such a list if the old one did. If it didn't, whatever the new server says from the old address goes back through the tunnel, and no list is needed. If it did, the new one gets at least as much room as the old one had, and never less than 131,072. The test with the big disk now counts the orders for four minutes after a landing.

## People in the middle of a request would wait for an answer that never comes

The old server may well answer while it is held, but nobody may hear it, as that order could be missing on the new server. So each of them has to be told that the connection is over, and asks again. The kernel can do that, but Linux 5.15 leaves out those that their program has closed already, and says it did them all. We found eight visitors who waited for 30 seconds. So the fence notes how far each connection had come, and Touchdown ends every one of them itself. That goes for half-made ones too: a visitor whom the old server had just greeted takes the connection for open, while the server is still waiting for their answer and has nothing to end. Between Amsterdam and Frankfurt, 14 ms apart, that was 4 of our 8 visitors.

## Going around

Until the old server is closed for good, any failure ends the landing, and the old server goes on with every order it confirmed. That takes less than a second after a crash, and up to 20 seconds when Virtax can't be reached any more. When something else hangs, it takes until the longest pause that you allow, which is 60 seconds unless you say otherwise. The copy stays good, so you can land again.

The landing is the first time that anything is written to the old server to stay: a small program and two services of systemd, so that it stays closed and leads people on after a restart, too.

## Ten servers out of one

From then on it is a Virtax server like any other, and can do what its old host could not. In [one test](../results/20261227T2252-boxd-forks-10/results.txt) ten more servers were made of one moment of a server that had just landed, with its memory. None of the ten started anew: all ten ran after 2.9 s, each with all 35,349 orders, and took orders of its own. All eleven shared one small test machine, though, so the last one took its first order after 45 s, and the people of the first server waited for up to 47 s meanwhile. In later tests it was up to [70 s](../results/20261228T1128-boxd-forks-10/results.txt). So many servers need a Virtax that may promise more memory than it has. Since 0.1.25 it only does so when told to (`overcommit` in its configuration).

That is now a command, `touchdown fork`. What is hard about it is what such a copy is: it doesn't know that it is one. It has the server's keys, also those of the tunnel by which the old server leads people on. If it could send a single packet there, the old server would take it for the new one, and people would order from a copy. So its network has no way out from the first moment on, no option changes that, and the tunnel's port can't be opened on it. [The test](../results/20261228T1506-boxd-forks-3/results.txt) tries to reach others from inside a copy, sends a hundred people to the old address meanwhile, and looks for their orders in the copy.

The server stands still while Virtax takes that moment. For Virtax that is an instant, as it copies no memory. For us it was 9.4, 16.9 and [23.9 s](../results/20261228T1522-boxd-forks-2/results.txt), for a server with 1 GB of memory and two or three copies. With ten copies it was [65 s](../results/20261228T1607-boxd-forks-10/results.txt), so the copies' start added to it there. We asked for a page that needs no disk 20 times a second, and that one was gone just as long. So it is the machine that stands still, and not only its database. We thought that it was our lab, where Virtax runs in a virtual machine that runs in another one, and each first touch of memory takes long. On 30 December we could measure it on a real server, with nothing in between. There the people of the server went [0.3 s](../results/20261230T0315-metal-forks-10/results.txt) without an order while ten copies were made, and [0.3](../results/20261230T0901-metal-forks-10/results.txt) and [0.4 s](../results/20261230T0908-metal-forks-10/results.txt) in two more runs. Virtax took 10 to 16 s to keep that moment, and the server went on meanwhile. At GitHub, with one virtual machine in between, it was 0.7 to 9.4 s for two copies. So if your Virtax runs in a virtual machine itself, try it at a quiet hour first.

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

## A new machine's memory is slow at the first touch

Its host gives it each page only when it is used, and takes back what the machine frees two seconds later. On a slow host an Ubuntu server spent most of its start on that. So the waiting machine writes to all its memory beforehand, and hands none back until its start is over. Handing none back took the pause there, by Touchdown's own count, from [19.3 s](../results/20261227T2047-boxd-pause-ubuntu-24.04/results.txt) to [8.1 s](../results/20261227T2059-boxd-pause-ubuntu-24.04/results.txt), with one landing each.

## People who come during the pause would wait far longer than the pause

Their system knocks again after 1, 3, 7 and then 15 seconds. The old server's kernel keeps the first packet of each of them, and sends it on the moment that the new server opens.

## People in the middle of a request would wait for an answer that never comes

The old server may well answer while it is held, but nobody may hear it, as that order could be missing on the new server. So each of them has to be told that the connection is over, and asks again. The kernel can do that, but Linux 5.15 leaves out those that their program has closed already, and says it did them all. We found eight visitors who waited for 30 seconds. So the fence notes how far each connection had come, and Touchdown ends every one of them itself. That goes for half-made ones too: a visitor whom the old server had just greeted takes the connection for open, while the server is still waiting for their answer and has nothing to end. Between Amsterdam and Frankfurt, 14 ms apart, that was 4 of our 8 visitors.

## Going around

Until the old server is closed for good, any failure ends the landing, and the old server goes on with every order it confirmed. After a crash that takes about a second, and up to 20 seconds when Virtax can't be reached any more. When something else hangs, it takes until the longest pause that you allow, which is 60 seconds unless you say otherwise. The copy stays good, so you can land again.

The landing is the first time that anything is written to the old server to stay: a small program and two services of systemd, so that it stays closed and leads people on after a restart, too.

## Ten servers out of one

From then on it is a Virtax server like any other, and can do what its old host could not. In [one test](../results/20261227T2252-boxd-forks-10/results.txt) ten more servers were made of one moment of a server that had just landed, with its memory. None of the ten started anew: all ten ran after 2.9 s, each with all 35,349 orders, and took orders of its own. All eleven shared one small test machine, though, so the last one took its first order after 45 s, and the people of the first server waited for up to 47 s meanwhile. In later tests it was up to [70 s](../results/20261228T1128-boxd-forks-10/results.txt). So many servers need a Virtax that may promise more memory than it has. Since 0.1.25 it only does so when told to (`overcommit` in its configuration).

That is now a command, `touchdown fork`. What is hard about it is what such a copy is: it doesn't know that it is one. It has the server's keys, also those of the tunnel by which the old server leads people on. If it could send a single packet there, the old server would take it for the new one, and people would order from a copy. So its network has no way out from the first moment on, no option changes that, and the tunnel's port can't be opened on it. [The test](../results/20261228T1506-boxd-forks-3/results.txt) tries to reach others from inside a copy, sends a hundred people to the old address meanwhile, and looks for their orders in the copy.

The server stands still while Virtax takes that moment. For Virtax that is an instant, as it copies no memory. For us it was 9.4, 16.9 and [23.9 s](../results/20261228T1522-boxd-forks-2/results.txt), for a server with 1 GB of memory and two or three copies. With ten copies it was [65 s](../results/20261228T1607-boxd-forks-10/results.txt), so the copies' start adds to it. We asked for a page that needs no disk 20 times a second, and that one was gone just as long. So it is the machine that stands still, and not only its database. We think that it is our lab: Virtax runs in a virtual machine there that runs in another one, and each first touch of memory takes long in such a place. We have no machine of its own to measure it on, so try it at a quiet hour first.

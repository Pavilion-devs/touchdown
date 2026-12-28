# What was hard, and what we did about it

The [README](../README.md) says what Touchdown does. This page is about the problems below that, for anyone who reads the code. If you read only four files:

| File | What it does |
|---|---|
| [`agent/ebpf/src/main.rs`](../agent/ebpf/src/main.rs) | Sees every write to the disk, in the old server's kernel |
| [`agent/src/copier.rs`](../agent/src/copier.rs) | Makes one moment out of a disk that never stands still |
| [`agent/src/copier_tests.rs`](../agent/src/copier_tests.rs) | Writes to that disk at the worst moments |
| [`agent/src/fence.rs`](../agent/src/fence.rs) | Sees to it that the two servers never both serve |

## A disk that is written to all the time cannot just be copied

Its blocks come from different moments. Every copy that starts, also in a rehearsal, begins from one moment at which writes were held and all blocks were there. Before it starts, both sides compare hashes of every 64 KiB.

## The kernel may skip a program that watches it

It does so when an interrupt comes in the middle of one: 506 times in one of our test runs. One missed write is a broken database. So each program is attached three times, a disk that hides its writes is refused at the start, and the agent keeps reading the whole disk again to look for a write that nobody told it of.

## Two live copies are worse than none

One entry in the old server's kernel decides, and it takes only the first answer: *committed* or *called off*. The old server lets nobody in from before the last block is sent until the answer is there. An order that arrives late does nothing. The new machine is marked as the server on Virtax before anything can reach it, so whoever cleans up after a crash knows which of the two may have served. After a loss of power in the middle, the old server comes back closed and says that it does not know how it ended.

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

The landing is the first time that anything is written to the old server: a small program and two services of systemd, so that it stays closed and leads people on after a restart, too.

## Ten servers out of one

From then on it is a Virtax server like any other, and can do what its old host could not. In [one test](../results/20261227T2252-boxd-forks-10/results.txt) ten more servers were made of one moment of a server that had just landed, with its memory. Taking that moment kept the people of the server waiting for up to 7.8 s. None of the ten started anew: all ten ran after 2.9 s, each with all 35,349 orders, and took orders of its own. All eleven shared one small test machine, though, so the last one took its first order after 45 s, and the people of the first server waited for up to 47 s meanwhile. So many servers need a Virtax that may promise more memory than it has. Since 0.1.25 it only does so when told to (`overcommit` in its configuration).

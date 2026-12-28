# Touchdown

**Moves a live Linux server into [Virtax](https://virtax.dev) while people keep using it, and its old address keeps working.**

The whole server comes along: its disk, its services, its containers, its users and its settings. Nothing has to be installed on it beforehand, and it does not restart. Before anything counts, Touchdown lands a throwaway copy and says what the copy lacks. When it lands for real, people wait for a few seconds. If anything is wrong at that moment, the old server goes on.

[One run on GitHub with ten moves into real Virtax](https://github.com/Pavilion-devs/touchdown/actions/runs/52213844669), all passed. [usetouchdown.xyz](https://usetouchdown.xyz) replays a landing and shows every test, those that failed too.

A real move of a Debian 12 server with PostgreSQL, while eight clients ordered from it without a pause. The seconds since the start are in front, and lines are left out; [the whole recording](results/20261227T2343-boxd-words-debian-12/words.txt) has them all.

```text
  1.22 $ touchdown approach old-server --name shop --open 80
 12.02   the receiver runs on Virtax, at 203.0.113.1:31458. The new server will be at 203.0.113.1:31463 for port 80
 36.08   first round done: 1.5 GiB in 23 s
 36.12 > rehearse
109.77     ✗ reports.service was started by hand on the old server, and nothing starts it when the server starts: `systemctl enable reports.service` there
109.78   rehearsal failed: put this right, on the old server or with `fix`, and rehearse again
109.84 > fix systemctl enable reports.service
109.85 > rehearse
165.69   rehearsal passed: 3.8 s after it got its disk the copy had all that the old server has
165.80 > land
208.84   the old server is held, and nobody is served from now on
212.54   landed: shop serves on Virtax, and the old server is fenced. Nobody was served for 3.8 s
212.62   who still comes to the old address is passed on to the new server
```

The clients of this move went 4.0 s without an order, and all 77,131 orders that the old server had confirmed were on the new one.

## Try it

You need a Linux computer (x86-64) or a Mac with an Apple processor to run it on, a Virtax cluster and its key, and a way to the old server over SSH as root, or as somebody who may use `sudo` without a password. Swap has to be off there (`swapoff -a`), as nothing can hold it back. `check` says whether a server can be moved, and why not.

```bash
curl -fsSL https://usetouchdown.xyz/install.sh | sh                      # for you alone, no password
export VIRTAX_API=… VIRTAX_API_KEY=…
touchdown check root@old.example.com                                     # changes nothing
touchdown approach root@old.example.com --name shop --open 80 --open 443
```

`approach` copies the server and keeps the copy up to date for as long as it runs. It takes orders meanwhile: `rehearse` as often as you like, `fix` what the rehearsal finds, and then `land`. `around` calls a landing off.

### Or leave it to your coding agent

`touchdown mcp` is an MCP server. Claude Code, Codex, Cursor and others can check a server with it, copy it, rehearse, and put right what the copy lacks, while the old server serves people. It cannot land by itself: Touchdown asks you, tells you what was changed, and wants the name of the move typed.

```bash
claude mcp add touchdown -e VIRTAX_API="$VIRTAX_API" -e VIRTAX_API_KEY="$VIRTAX_API_KEY" -- touchdown mcp
codex mcp add touchdown --env VIRTAX_API="$VIRTAX_API" --env VIRTAX_API_KEY="$VIRTAX_API_KEY" -- touchdown mcp
```

The question holds back an agent that uses these tools. One that may also run any command on your computer has your keys within reach, so read what it wants to run.

The move goes on when the agent's session ends, and the next one finds it again. `touchdown moves` shows it to you too.

To build it yourself: `cargo build --release` with Rust 1.100, `bpf-linker`, and the target `x86_64-unknown-linux-musl`. The [workflow](.github/workflows/release.yml) shows every step.

## What happens

![One program on your computer drives a small agent on the old server and machines on Virtax](site/drawings/parts.svg)

1. **Copy.** A small program goes to the old server over SSH and runs from memory. It sends the whole disk to Virtax, and then again and again only what has changed meanwhile. eBPF programs in the kernel tell it which blocks were written.
2. **Rehearse.** The old server's writes are held for about 0.1 s, so that the copy is whole. Virtax copies that disk in an instant, and the copy starts on a network with no way out. Touchdown compares it with the old server: services, ports, mounts, programs that somebody once started by hand. What is missing is said in one line each, and the copy is thrown away.
3. **Land.** The new machine starts early and waits, without a disk. Then the old server is fenced and held, the last blocks go over, both sides compare hashes, and the disk is plugged into the waiting machine. When everything that ran on the old server runs on the new one, the old one is closed for good.
4. **Lead people on.** Whoever still comes to the old address is led through a tunnel to the new server, which sees who they really are. Change your DNS when it suits you. `touchdown visitors` lists who still comes that way, so you know when the old server can be turned off.
5. **Or go around.** Until the old server is closed for good, any failure ends the landing, and the old server goes on with every order it confirmed. After a crash that takes about a second, and up to 20 seconds when Virtax cannot be reached any more. When something else hangs, it takes until the longest pause that you allow, which is 60 seconds unless you say otherwise. The copy stays good, so you can land again.

The landing is the first time that anything is written to the old server: a small program and two services of systemd, so that it stays closed and leads people on after a restart, too.

From then on it is a Virtax server like any other, and can do what its old host could not. In [one test](results/20261227T2252-boxd-forks-10/results.txt) ten more servers were made of one moment of a server that had just landed, with its memory. Taking that moment kept the people of the server waiting for up to 7.8 s. None of the ten started anew: all ten ran after 2.9 s, each with all 35,349 orders, and took orders of its own. All eleven shared one small test machine, though, so the last one took its first order after 45 s, and the people of the first server waited for up to 47 s meanwhile.

## Why it is hard, and what we do about it

**A disk that is written to all the time cannot just be copied.** Its blocks come from different moments. Every copy that starts, also in a rehearsal, begins from one moment at which writes were held and all blocks were there. Before it starts, both sides compare hashes of every 64 KiB.

**The kernel may skip a program that watches it.** It does so when an interrupt comes in the middle of one: 506 times in one of our test runs. One missed write is a broken database. So each program is attached three times, a disk that hides its writes is refused at the start, and the agent keeps reading the whole disk again to look for a write that nobody told it of.

**Two live copies are worse than none.** One entry in the old server's kernel decides, and it takes only the first answer: *committed* or *called off*. The old server lets nobody in from before the last block is sent until the answer is there. An order that arrives late does nothing. The new machine is marked as the server on Virtax before anything can reach it, so whoever cleans up after a crash knows which of the two may have served. After a loss of power in the middle, the old server comes back closed and says that it does not know how it ended.

**A held server must never stay held.** A watchdog lets it go when the agent dies, even by `kill -9`. It is locked in memory and touches no file, as one write to a held disk would stop it for good.

**A copied server does not start by itself on another platform.** Another way to boot, other disks, another network card, another address. The fitter changes that on the copy, never on the old server. One small boot disk for all servers hands over to the server's own boot menu, so its own kernel updates go on working.

**Starting takes long.** So the slow parts happen before: the new machine already runs when the old server is held. Its kernel is up, its devices are found, their drivers are there, and the start-up image stands at the line where it mounts the server's disk. This is made from two things that Virtax does well: copying a disk in an instant, and plugging a disk into a running machine.

**A new machine's memory is slow at the first touch.** Its host gives it each page only when it is used, and takes back what the machine frees two seconds later. On a slow host an Ubuntu server spent most of its start on that. So the waiting machine writes to all its memory beforehand, and hands none back until its start is over. Handing none back took the pause there, by Touchdown's own count, from [19.3 s](results/20261227T2047-boxd-pause-ubuntu-24.04/results.txt) to [8.1 s](results/20261227T2059-boxd-pause-ubuntu-24.04/results.txt), with one landing each.

**People who come during the pause would wait far longer than the pause.** Their system knocks again after 1, 3, 7 and then 15 seconds. The old server's kernel keeps the first packet of each of them, and sends it on the moment that the new server opens.

**People in the middle of a request would wait for an answer that never comes.** The old server may well answer while it is held, but nobody may hear it, as that order could be missing on the new server. So each of them has to be told that the connection is over, and asks again. The kernel can do that, but Linux 5.15 leaves out those that their program has closed already, and says it did them all. We found eight visitors who waited for 30 seconds. So the fence notes how far each connection had come, and Touchdown ends every one of them itself. That goes for half-made ones too: a visitor whom the old server had just greeted takes the connection for open, while the server is still waiting for their answer and has nothing to end. Between Amsterdam and Frankfurt, 14 ms apart, that was 4 of our 8 visitors.

## What we measured

These are all runs since the first landing, so also those of earlier versions; the times further down are of the present one. Every number comes from a run that you can look up: on [GitHub](https://github.com/Pavilion-devs/touchdown/actions), or in [`results`](results) for those on machines that we rented at [boxd](https://boxd.sh). Runs that failed are there too.

<!-- measured -->
| What | How often | How it ended |
| - | - | - |
| A server lands on real Virtax while eight clients order without a pause | 147 landings | 4,715,321 confirmed orders, none lost, no number given twice |
| Something is killed at a random moment of a landing: our program on the old server, its watchdog, the connection, the receiver, or the server's power | 1,544 kills | 1,540 times exactly one server had the say, with every confirmed order. After a loss of power that is told by a person. Four early ones showed two mistakes: a server that served said that it did not know, and our question how it had ended got no answer. Since both are mended, 1,380 in a row were right |
| The same with a whole landing on real Virtax, and the new machine too | 126 kills | 123 times the same. Once the receiver was gone, and Touchdown waited for it for over two minutes without a word, while the old server served. Twice the new server had been switched off right after the landing, and Touchdown said that it serves. Since both are mended, 73 in a row were right |
| The copy is compared with the disk byte by byte, while programs had written to it as fast as they could | 111 times | 110 the same, 1 not compared because of a mistake in our first test |
| A copy is taken in the middle of all that, and checked | 281 copies | All file systems clean, all confirmed writes there. 108 of them were started, with a sound database |
<!-- end -->

The longest that the clients went without an order, with a database that takes orders all the time. Each number is one landing. Touchdown's own count, as in the recording above, is a little shorter, because it cannot see the way to the clients:

<!-- pauses -->
| | At GitHub | At boxd, in a machine inside a machine inside a machine |
| - | - | - |
| Debian 12 | 2.8, 3.0, 3.1, 3.3, 3.4, 3.7 s | 3.8, 4.0, 4.1, 4.2, 4.3, 4.4, 6.2 s |
| Debian 13 |  | 6.4, 7.4 s |
| Ubuntu 22.04 | 4.9 s | 5.5, 5.9 s |
| Ubuntu 24.04 | 2.6, 4.7 s | 6.3, 6.5, 7.4, 10.5 s |
| Ubuntu 26.04 |  | 8.9, 10.0 s |
| Ubuntu Server 24.04 with LVM, as its own installer makes it |  | 5.9, 6.0 s |
| Debian 12, the shop in containers | 4.1 s | 7.7 s |
| The company's server | 6.7 s | 9.1 s |
| 40 GiB, of which 10 MiB are written each second |  | 5.6 s |
| 64 GiB, of which 22 MiB are written each second |  | 41.1 s |
| A rented server at a hosting company in Amsterdam, over the internet |  | 5.3, 5.5, 5.6 s |
<!-- end -->

**One server had nearly everything that a small company has on one machine:** MariaDB, Redis, PostgreSQL and a web server, mail that waits to be sent, users, file rights and a 3 GB file that is mostly holes, a firewall, a timer, and three containers, of which one may do anything and one uses the server's own network. It moved in one go, and [all of it was as before](results/20261227T2209-boxd-company-debian-12/results.txt). After two of three such landings at boxd its orders then stopped for about 1.1 s every 2.9 s. At GitHub, on a machine that is less deep inside others, they did not stop once in the 18 s that we watched. We think that the host takes back memory slowly there, but have not proven it.

**Over the real internet:** a rented server in Amsterdam moved to Virtax in Frankfurt, 14 ms away, three times, while eight clients ordered from it by its public address. The copy took four to five minutes, and about 200 orders a second came in all the time. At the landing the clients went 5.5, 5.3 and 5.6 s without an order, and then on at the same address. None of the 274,323 confirmed orders was lost ([first](results/20261228T0051-boxd-internet-ubuntu-24.04/results.txt), [second](results/20261228T0121-boxd-internet-ubuntu-24.04/results.txt) and [third](results/20261228T0207-boxd-internet-ubuntu-24.04/results.txt) time). Our Virtax machine has no public address, so a WireGuard link stood in between, and that showed us [a mistake](results/20261228T0038-boxd-internet-ubuntu-24.04/correction.txt): after the landing the old server passed on the packets of its own link too, which cut it. Touchdown now finds such a link and leaves it open.

## What it cannot do

- **Memory does not come along.** Programs start again on the new server, as after a loss of power, and open connections end. A database that writes a lot needs longer for that. `before` can run a checkpoint right before the landing.
- **A server that writes about as fast as its line can carry waits longer.** One wrote 22 MiB each second, over a line that took about as much, and [33 of its 41 seconds](results/20261228T0055-boxd-big-64/results.txt) went into the last blocks. Touchdown now says so before it holds such a server, and does not hold it at all if `--pause` is too short for it.
- **Debian 12 and 13, Ubuntu 22.04, 24.04 and 26.04 on x86-64, with ext4 on one disk**, on partitions or on LVM as the installer of Ubuntu Server sets it up. XFS, RAID, encrypted disks, and volumes of LVM that have a snapshot or lie on several disks are refused at the start, with the reason.
- **The old server has to stay on** for as long as people come to its address. They are led on by IPv4 only.
- **Swap has to be off** while it is copied.
- **Traffic that the old server only forwards for others**, such as virtual machines on it, does not go through the fence.

## What is new, and what is not

Copying a disk while it changes and sending only the changes is old: DRBD does it, and so do the migration services of the big clouds. Fencing the old side first is an old rule, too. We have not found another tool that does these together:

- rehearsing the whole landing on a copy, as often as you like, and comparing what runs
- needing nothing prepared on the old server: no agent to install, no module, no restart, no LVM
- one decision in the old server's kernel that closes it, and from then on leads people to the new one

## The parts

| Folder | What it is |
| - | - |
| `touchdown` | What you run. It drives Virtax through its Rust SDK, and the old server over SSH |
| `agent` | Runs on the old server, from memory: watches writes, sends blocks, holds, fences. The kernel programs are in `agent/ebpf` |
| `receiver` | Runs in a Virtax machine and writes the disk |
| `fitter` | Makes a copy fit for Virtax, waits for its disk, and says what runs on it |
| `wire` | How they talk: Noise encryption, hashes, and the tunnel |
| `gate` | The first test of all: whether a disk that was written block by block starts on Virtax |
| `*/test` | The tests, as scripts that also run on your own machine |
| `release` | Packs the download, with the licences of all that is in it |
| `site` | The page with replays, docs, all tests and the drawings |

If you read only four files: [`agent/ebpf/src/main.rs`](agent/ebpf/src/main.rs) sees every write, [`agent/src/copier.rs`](agent/src/copier.rs) makes one moment out of a disk that never stands still, [`agent/src/copier_tests.rs`](agent/src/copier_tests.rs) writes to it at the worst moments, and [`agent/src/fence.rs`](agent/src/fence.rs) sees to it that the two servers never both serve.

## Licence

[Apache-2.0](LICENSE). The programs for the kernel, in `agent/ebpf`, may be used under the GPL, version 2, instead, as the kernel lets only programs with such a licence use all that it offers. The download's boot disk contains GNU GRUB, whose source is beside the download, and [`NOTICE`](NOTICE) says what else is in it.

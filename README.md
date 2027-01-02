# Touchdown

**Move a live server into Virtax while people keep using it.**

**Every test we ran, failures included: [usetouchdown.xyz/tests](https://www.usetouchdown.xyz/tests/)**

Point Touchdown at a running Linux server and it copies the whole thing into [Virtax](https://virtax.dev): disk, services, containers, users and settings. It then tries the copy out where nobody can see it, tells you what would break, and lands it. People wait a few seconds, and the address they know keeps working. If anything is wrong at that moment, the old server just goes on.

Virtax is what makes this work. It copies a disk in an instant, so every rehearsal gets a whole server to break. And it plugs a disk into a machine that's already running, so nearly all of the new server's start is over before anyone waits.

It's built for anyone who wants to move to Virtax but has a server that can't be switched off for an evening.

- **Live site:** [usetouchdown.xyz](https://usetouchdown.xyz)
- **Docs:** [usetouchdown.xyz/docs](https://usetouchdown.xyz/docs/)
- **Architecture:** [which part runs where, and how a landing goes](https://usetouchdown.xyz/architecture/)
- **Tests, written out:** [what we measured, and what went wrong](TESTS.md)
- **For judges:** [the 2-minute path](JUDGE.md)
- **Demo video:** [on YouTube, 2:49](https://youtu.be/AxlhZlRbSSY). It was made on 1 January, and its numbers are from that morning. [The landing in it is a real one](TESTS.md#the-landing-in-the-video).
- **Posts on X:** [killed in the middle of a landing](https://x.com/pavsmavs/status/2137914292976689190) (29 December), [a live server moved from a phone](https://x.com/pavsmavs/status/2138103298322534761) (30 December), and [1.1 s instead of 3.2 s](https://x.com/pavsmavs/status/2138923330262495499) (1 January)

![A landing: the old server is held at 77,131 confirmed orders, the plane comes down, and the new server on Virtax goes on taking orders](docs/touchdown.gif)

*A recorded replay of a real landing at real speed, the same one you get in the [2-minute judge path](JUDGE.md).*

The disk comes along, the memory doesn't: programs start again on the new server, and open connections end.

## Who it's for, and the time it saves

Your server has run for years. Nobody remembers everything that was set up on it, and people use it day and night. Either you set it all up again by hand and hope you forgot nothing, or you switch it off, copy it, and hope it starts.

| For a rented server we moved from Amsterdam to Frankfurt, three times | Nobody is served for |
|---|---|
| Switch it off, copy its disk, start the copy | at least 4 to 5 minutes (estimate) |
| Touchdown | 5.3 to 5.6 seconds (measured) |

The estimate is only the time that the copying took us, for 2.3 GiB. Starting the copy, and finding out what it lacks, would come on top. With Touchdown the copying takes just as long, but people use the server meanwhile. The 5.3 to 5.6 s are the longest gaps between the orders of eight clients; the longest that any one visitor waited was 6.1 s.

## What it does

- **Copies a server while people use it.** After the first round only changes are sent. Nothing has to be installed beforehand, and the server doesn't restart.
- **Rehearses before anything counts.** A throwaway copy starts on a network with no way out, and Touchdown compares it with the old server: services, ports, mounts, and programs that somebody once started by hand. You get one line for each thing that's missing. In [one recorded move](results/20261227T2343-boxd-words-debian-12/words.txt) it finds one, `fix` puts it right, and the next rehearsal passes 56 seconds later.
- **Lands in seconds.** The old server is held, the last blocks go over, both sides compare hashes, and Virtax plugs the disk into a machine that's already running.
- **Lands in about a second, if all your data is in one PostgreSQL.** With `approach --follow`, from version 0.1.3 on, the new server starts before the landing, and its database follows the old one's, so it only has to take over. [Why we stopped there, and not at 30 ms](design/faster.md#where-we-stopped-and-why).
- **Keeps the old address working.** The old server leads everyone who still comes to it through a tunnel to the new one, which sees who they really are. Change your DNS when it suits you.
- **Makes running copies of the server that landed.** `touchdown fork` starts them all out of one moment, with everything the server has in memory, so you can try an update on a copy first. On a real server it took 8.5 to 15.8 s to keep that moment, and ten copies ran 1.0 to 2.3 s later. Its people went [0.3](results/20261230T0315-metal-forks-10/results.txt) to [0.4 s](results/20261230T0908-metal-forks-10/results.txt) without an order. Where Virtax runs in a virtual machine itself, the server can stand still for far longer: on our small test machine up to [24 s](results/20261228T1522-boxd-forks-2/results.txt) for two or three copies, and up to [70 s](results/20261228T1128-boxd-forks-10/results.txt) for ten.
- **Works with your coding agent.** `touchdown mcp` lets Claude Code, Codex or Cursor prepare the whole move. The landing stays yours: it only happens once you allow it.

## What's hard about it

- **The disk never stands still.** eBPF programs in the old server's kernel see every write. The kernel may skip such a program, and did so 506 times in one of our runs. So each is attached three times, and the agent keeps looking for a write that nobody told it of.
- **There must never be two servers.** One entry in the old server's kernel decides who serves, and it takes only the first answer. We killed something in the middle of a landing more than 2,500 times to check that.
- **Starting a server takes long, and nobody should wait for it.** The new machine starts early, runs the old server's own kernel, and has already used all its memory once. It then stands at the line where it mounts the disk that it doesn't have yet.
- **People are in the middle of something.** An answer that the old server gives while it's held must not get out, as that order could be missing on the new one. So Touchdown ends each open connection exactly where it stood, and keeps the first packet of everyone who comes during the pause.
- **A held server must never stay held.** A watchdog lets it go, even when the agent dies by `kill -9`.

What we did about each of these, and what we got wrong at first, is in [docs/ENGINEERING.md](docs/ENGINEERING.md).

## Try it

**See it now: [usetouchdown.xyz/replay](https://usetouchdown.xyz/replay/).** Three recorded landings: one goes well, one is killed halfway, one is called off. Nothing to install.

**Land one yourself, on GitHub's machines.** You need a GitHub account, and nothing else:

1. [Fork this repository](https://github.com/Pavilion-devs/touchdown/fork), open *Actions* in your fork, and allow workflows there.
2. Pick *land a server yourself* and press *Run workflow*.
3. After a few minutes the run's page shows a link. It leads to a live server that eight customers order from. Order something too, kill Touchdown in the middle of the landing, then land it, and see where your orders are.

The link is a free tunnel by Cloudflare, under [its terms](https://www.cloudflare.com/website-terms/), and whoever has it can press the buttons. It mostly comes within three or four minutes, but on a slow day it took 13. The server is made ready meanwhile. If there is no link after 15 minutes, the run presses the buttons itself, and its page says what came of it. What runs there is in [`try`](try).

The 2-minute path for judges is in [JUDGE.md](JUDGE.md).

To move a server, you need a Virtax cluster and its key, with as much free memory as the server has plus about 1.5 GB, and SSH to the server as root or as somebody who may use `sudo` without a password. Touchdown runs on x86-64 Linux and on Macs with an Apple processor:

```bash
curl -fsSL https://usetouchdown.xyz/install.sh | sh
export VIRTAX_API=… VIRTAX_API_KEY=…
touchdown check root@old.example.com
```

If your shell doesn't find `touchdown`, `~/.local/bin` isn't in its `PATH` yet: the installer prints the line to add.

`check` changes nothing. It says whether your server can be moved, and why not. Swap has to be off, for example: `swapoff -a`. Then begin:

```bash
touchdown approach root@old.example.com --name shop --open 80 --open 443
```

It copies the server and keeps the copy up to date for as long as it runs. Type `rehearse` as often as you like, `fix` what it finds, and then `land`. The [docs](https://usetouchdown.xyz/docs/) go through each step.

**With a coding agent**, add Touchdown to it and say which server to move:

```bash
claude mcp add touchdown -e VIRTAX_API="$VIRTAX_API" -e VIRTAX_API_KEY="$VIRTAX_API_KEY" -- touchdown mcp
```

It can check, copy, rehearse and fix, but it can't land: Touchdown wants you to type the name of the move, in your agent's program or, if that can't show you the question, in a terminal. That holds back an agent that uses these tools. One that may run any command on your computer also has your keys within reach, so read what it wants to run.

**From your phone**, with Claude Code's Remote Control: [this is how](https://usetouchdown.xyz/docs/#phone). [We tried it](TESTS.md#led-from-a-phone) with a test server, which ran on Virtax 5 minutes and 6 seconds after the first message. Its clients went 3.1 s without an order.

**Build it yourself.** The command's own tests need no server, only [rustup](https://rustup.rs), which gets the right Rust by itself:

```bash
cargo test -p touchdown
```

All of it is built on Linux. That also takes `bpf-linker` and a nightly Rust for the kernel programs, and GRUB and mtools for the small boot disk: the [workflow](.github/workflows/release.yml) shows every step.

## How it works

![Touchdown's parts: the command on your computer, the agent and the fence on the old server, and the receiver, the rehearsals and the new server on Virtax](docs/architecture.png)

The diagram is a real Excalidraw file: open [`site/drawings/parts.excalidraw`](site/drawings/parts.excalidraw) at excalidraw.com to edit it.

1. **Copy.** A small agent goes to the old server over SSH and runs from memory. It sends the whole disk, and then again and again what has changed.
2. **Rehearse.** Writes are held for about 0.1 s so that the copy is one moment. That copy starts, is compared, and is thrown away.
3. **Land.** The old server is fenced and held, the last blocks go over, and the waiting machine gets its disk. Once everything that ran before runs again, the old server is closed for good and serves nobody itself any more.
4. **Lead people on.** The old server only passes on whoever still comes to its address. `touchdown visitors` lists them and says for how long it has counted, so you know when to switch the old one off.

### What we use of Virtax, and why

| Step | Virtax feature | Why |
|---|---|---|
| Receive the disk | A machine that starts from a small image, with a disk and a public port | The old server only needs to reach one port. The receiver is sent into the running machine, so there's no image of ours to publish. |
| Rehearse | Copies of a disk, made in an instant, and networks with no way out | Each rehearsal gets a whole server to break, and can't write to your customers. |
| Land | Plugging a disk into a running machine | Nearly all of a server's start is over before the old one is held. |
| Open the door | Public ports that point somewhere else | The new server's address is known from the start, and people reach it only once it serves. |
| Clean up after a crash | Labels | They say which machine is the server, so nothing has to be remembered on your computer. |
| Try things on a copy | Points: one moment of a machine, with its memory, that others start from | `touchdown fork` makes running copies of the server that landed. |
| Drive it all | The Rust SDK | Touchdown calls Virtax directly, and hears from it when something is ready. |

### What it changes

| Where | When | What |
|---|---|---|
| Old server | Until the landing | Nothing that stays. To see that its kernel reports every write, one small file without a name is written, and is gone at once |
| Old server | At the landing | A small program and two systemd services, so that it stays closed and leads people on after a restart, too. They're removed if the landing is called off |
| The copy | Before it starts | Another way to boot, [4 KiB of memory that Linux leaves alone](docs/ENGINEERING.md#a-server-that-restarted-itself-could-not-find-its-way-back), the network card and the address, and what you told it to `fix` |

### When something fails

- **Touchdown is killed, or your connection drops:** a watchdog lets the old server go on by itself. `touchdown settle` then brings both sides to one end.
- **The old server can't reach Virtax any more:** within 20 seconds the landing is called off, and the old server goes on.
- **The new server doesn't come up as it did in the rehearsal:** the old one goes on, and you're told why. A landing that isn't through after 60 seconds, or what you set with `--pause`, is called off.
- **The old server loses its power halfway:** it comes back closed, as it can't know whether the new one serves. Touchdown does know, and opens it again. If Touchdown is gone too, `touchdown settle` does that.
- **The new server is lost for good later on:** `touchdown settle --take-back` has the old one serve again, as it was when you landed. If the whole cluster is gone, `/etc/touchdown-fence/agent settle alone` does that on the old server itself.
- **Docker Hub refuses the small image our machines start from:** Touchdown says so after a minute, cleans up, and names another registry.

## Tests

A server that takes orders all the time is moved into real Virtax, and every confirmed order is counted on the other side. Every number below is written by [`site/table.py`](site/table.py) from the saved results; the full account, failures included, is in [TESTS.md](TESTS.md). Orders and kills are those of all versions so far, the pauses only those of the present one.

<!-- results -->
| What | Result |
|---|---|
| Orders | **None lost** of 41,582,762 confirmed ones in 1,909 landings on real Virtax, and no number given twice. Eight clients order all the time. |
| Pause | The clients go **1.3 to 7.1 s** without an order on GitHub's runners, and 1.7 to 6.1 s on a real server. Three more times it was 8.2 to 11.0 s at GitHub, as [one packet was lost](docs/ENGINEERING.md#the-first-packet-to-the-new-server-can-be-lost); that's mended. Once it was 32.8 s, as [the new server's start took thirty seconds longer](docs/ENGINEERING.md#one-start-took-thirty-seconds-longer) than any other. On our test machine at boxd, where Virtax runs in a machine inside a machine inside a machine, it's 3.8 to 10.5 s. |
| On real hardware | 308 of these landings were on a rented server with no virtual machine under Virtax: **1.7 to 6.1 s** when nothing was broken on purpose, and none of 3,614,097 confirmed orders lost. 390 times we killed something in the middle: 389 ended right, and once `settle` first said that it knew of no new server while one served. That's mended. |
| With `--follow` | **0.4 to 1.5 s** at GitHub, and 0.5 to 1.7 s on the real server. That's for a server whose only data is in one PostgreSQL. When its disk was kept busy on purpose, it was up to 4.8 s. |
| The worst pause | **41.1 s**, for a server that writes about as fast as its line can carry. Touchdown says so before it holds such a server. |
| Over the internet | A rented server in Amsterdam landed in Frankfurt three times: **5.3 to 5.6 s**, and none of 274,323 confirmed orders lost. |
| Killed on real Virtax | **982 of 989** kills at a random moment ended right, the last 279 in a row. The 7 others showed four mistakes, all mended. |
| Killed in the lab | **1,542 of 1,546** ended right, the last 1,382 in a row. There the copy goes to a plain disk, so a round is quicker. |
| The copy | **245 of 246** comparisons, byte by byte and with programs writing all the time, found it the same. The other one compared nothing, because of a mistake in our first test. |
| Everything | 1,876 test runs, 16,759 checks passed and 206 failed. Those are [there too](https://usetouchdown.xyz/tests/). |
<!-- end -->

"Ended right" means that exactly one server had the say, with every confirmed order. In the lab there is no Virtax to ask, so after a loss of power the test tells the old server itself.

### Reproduce it

**Without a server.** What every run wrote down is in the repo, collected in `site/tests.json`. This writes the tables again from it, and `git diff` should come back empty.

```bash
python3 -I site/table.py
git diff --stat
```

**With a real Virtax cluster, on GitHub.** Fork the repo, open **Actions**, pick **into virtax** and press **Run workflow**. Each test gets a runner with an old server and a Virtax cluster of its own. [This run](https://github.com/Pavilion-devs/touchdown/actions/runs/53108703523) had 24 tests on Virtax 0.1.30, and all passed.

## What is new, and what is not

Copying a disk while it changes and sending only the changes is old: DRBD does it, and so do the migration services of the big clouds. Fencing the old side first is an old rule, too. We haven't found another tool that does these together:

- rehearsing the whole landing on a copy, as often as you like, and comparing what runs
- needing nothing prepared on the old server: no agent to install, no module, no restart, no LVM
- one decision in the old server's kernel that closes it, and from then on leads people to the new one

## Limits

- **Memory stays behind.** A program starts on the new server as it does after a loss of power. A database that writes a lot needs longer for that; `before` can run a checkpoint right before the landing.
- **Tested systems only.** Debian 12 and 13, and Ubuntu 22.04, 24.04 and 26.04, on x86-64, with ext4 on one disk, on partitions or on LVM as Ubuntu Server's installer sets it up. XFS, RAID, encrypted disks, and LVM volumes that have a snapshot or lie on several disks are refused at the start, with the reason.
- **Swap has to be off** on the old server while it's copied.
- **The old server has to stay on** for as long as people come to its address. They're led on by IPv4 only.
- **After a landing, SSH to the old server works only from the address you moved it from.** Everyone else gets to the new one. If your address changes, only the hosting company's console gets you there.
- **Some programs that answer by UDP aren't heard at the old address.** One that takes UDP on all addresses and doesn't say from which it answers, as some game servers do, answers from the new address. TCP isn't affected.
- **Containers that you add after a landing answer at the new address only**, if the old server had neither containers nor a firewall that keeps track of connections.
- **Forwarded traffic isn't fenced.** That's what the old server only passes on for others, such as virtual machines on it.
- **Very busy disks mean a longer pause.** What a server writes faster than its line can carry has to go over while people wait.

## Privacy

- Your disk goes from the old server straight to your own Virtax cluster, encrypted with a key made for this one move. Nothing goes to us.
- A rehearsal's copy has no way out, so it can't send mail or charge cards twice. It's removed afterwards.
- Your cluster's key stays on your computer. Moves that a coding agent begins keep a log there that only you can read.

## Repository

| Path | What |
|---|---|
| `touchdown/` | What you run: drives Virtax through its Rust SDK and the old server over SSH, and serves coding agents |
| `agent/` | Runs on the old server, from memory: sees writes, sends blocks, holds, fences. Its kernel programs are in `agent/ebpf/` |
| `receiver/` | Runs in a Virtax machine and writes the disk |
| `fitter/` | Makes a copy fit for Virtax, waits for its disk, and says what runs on it |
| `wire/` | How they talk: Noise encryption, hashes, and the tunnel |
| `gate/` | The first test of all: does a disk that was written block by block start on Virtax? |
| `*/test/` | The tests, as scripts |
| `results/` | What every test on our rented machines wrote down, failures included |
| `release/` | The download, its installer, and the licences of all that's in it |
| `site/` | The site: replays, docs, tests and drawings |

## Licence

The code is [Apache-2.0](LICENSE) licensed. The kernel programs in `agent/ebpf/` may be used under the GPL, version 2, instead, as the kernel lets only programs with such a licence use all that it offers. The download's boot disk contains GNU GRUB, whose source is beside the download; [NOTICE](NOTICE) says what else is in it.

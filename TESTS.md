# Tests

These are all runs since the first landing, so also those of earlier versions; the times further down are of the present one. Every number comes from a run that you can look up: on [GitHub](https://github.com/Pavilion-devs/touchdown/actions), or in [`results`](results) for those on machines that we rented: at [boxd](https://boxd.sh), and a [real server](#on-a-real-server) at [Cherry Servers](https://www.cherryservers.com). Runs that failed are there too. When somebody [lands a server themself](JUDGE.md#land-a-server-yourself), that isn't counted.

You can also click through all of them at [usetouchdown.xyz/tests](https://usetouchdown.xyz/tests/).

## Everything together

<!-- measured -->
| What | How often | How it ended |
| - | - | - |
| A server lands on real Virtax while eight clients order without a pause | 1,909 landings | 41,582,762 confirmed orders, none lost, no number given twice |
| Something is killed at a random moment of a landing: our program on the old server, its watchdog, the connection, the receiver, or the server's power | 1,546 kills | 1,542 times exactly one server had the say, with every confirmed order. After a loss of power that is told by a person. Four early ones showed two mistakes: a server that served said that it did not know, and our question how it had ended got no answer. Since both are mended, 1,382 in a row were right |
| The same with a whole landing on real Virtax, and the new machine too | 989 kills | 982 times the same. Twice the receiver was gone, and Touchdown waited for it for two minutes, while the old server served. Twice the new server had been switched off right after the landing, and Touchdown said that it serves. Twice the old server lost its power, and nobody served until a person decided, although Touchdown could have known. And once `settle` said that it knew of no new server, half a second after the kill, while one served. All four are mended, and the last 279 in a row were right |
| The copy is compared with the disk byte by byte, while programs had written to it as fast as they could | 246 times | 245 the same, 1 not compared because of a mistake in our first test |
| A copy is taken in the middle of all that, and checked | 636 copies | All file systems clean, all confirmed writes there. 233 of them were started, with a sound database. 2 more could not be checked, because of a mistake in our test |
<!-- end -->

## How long people wait

The longest that the clients went without an order, with a database that takes orders all the time. Each number is one landing. Touchdown's own count is a little shorter, because it cannot see the way to the clients:

<!-- pauses -->
| | At GitHub, in a virtual machine | On a real server, with nothing in between | At boxd, in a machine inside a machine inside a machine |
| - | - | - | - |
| Debian 12 | 1.3, 1.4, 1.5, 1.6, 1.7, 1.8, 1.9, 2.0, 2.1, 2.2, 2.3, 2.4, 2.5, 2.6, 2.7, 2.8, 2.9, 3.0, 3.1, 3.2, 3.3, 3.4, 3.6, 3.7, 8.2 s | 1.7, 1.9, 2.6, 2.7, 2.8 s | 3.8, 4.0, 4.1, 4.2, 4.3, 4.4, 4.5, 4.6, 5.2, 5.4, 6.2 s |
| Debian 13 | 1.9, 2.0, 2.2, 2.3, 2.4, 2.6, 2.7, 2.8, 2.9, 3.0, 3.1, 3.2, 3.3, 3.4, 3.6, 3.7, 3.8, 3.9 s | 3.0 s | 6.4, 7.4, 8.4 s |
| Ubuntu 22.04 | 2.3, 2.4, 2.5, 2.6, 2.7, 2.8, 2.9, 3.0, 3.1, 3.2, 3.3, 3.4, 3.5, 3.6, 3.7, 3.8, 4.0, 4.1, 4.9, 8.9 s | 3.1, 3.2 s | 5.5, 5.9, 6.2 s |
| Ubuntu 24.04 | 1.9, 2.0, 2.1, 2.2, 2.3, 2.4, 2.6, 2.7, 2.8, 3.0, 3.1, 3.2, 3.3, 3.4, 3.6, 3.7, 3.8, 3.9, 4.0, 4.1, 4.2, 4.7, 32.8 s | 2.8, 3.0, 3.1, 3.3 s | 6.3, 6.5, 7.4, 10.5 s |
| Ubuntu 26.04 | 3.6, 3.7, 4.3, 4.4, 4.6, 4.7, 4.8, 4.9, 5.0, 5.1, 5.2, 5.3, 5.4, 5.5, 5.6, 5.7, 5.8, 5.9, 6.0, 6.2, 6.4, 6.7, 6.8, 6.9, 7.1, 11.0 s | 5.5, 5.7, 6.1 s | 8.9, 9.4, 10.0 s |
| Ubuntu Server 24.04 with LVM, as its own installer makes it |  | 2.9 s | 5.9, 6.0 s |
| Debian 12, the shop in containers | 3.2, 3.4, 3.6, 3.7, 3.8, 3.9, 4.0, 4.1, 4.2, 4.3, 4.4, 4.5, 4.6, 4.7, 4.8, 4.9, 5.0, 5.1, 5.2, 5.3 s | 3.9, 4.0, 4.2, 4.4, 4.5, 4.7, 4.8 s | 6.9, 7.7 s |
| The company's server | 4.0, 4.2, 4.3, 4.5, 4.8, 4.9, 5.0, 5.1, 5.2, 5.3, 5.4, 5.5, 5.6, 5.7, 5.8, 5.9, 6.0, 6.1, 6.3, 6.5, 6.7 s | 4.7, 4.8, 4.9, 5.0, 5.1, 5.4, 5.6, 5.9 s | 8.4, 9.1 s |
| 40 GiB, of which 10 MiB are written each second |  | 2.9, 3.0, 3.2 s | 5.6 s |
| 64 GiB, of which 22 MiB are written each second |  |  | 41.1 s |
| A rented server at a hosting company in Amsterdam, over the internet |  |  | 5.3, 5.5, 5.6 s |
| Debian 12, with `--follow` | 0.4, 0.5, 0.6, 0.7, 0.8 s | 0.5, 0.7, 1.2 s |  |
| Debian 13, with `--follow` | 0.5, 0.6, 0.7, 0.8, 0.9, 1.0 s |  |  |
| Ubuntu 22.04, with `--follow` | 0.5, 0.6, 0.7, 0.8 s |  |  |
| Ubuntu 24.04, with `--follow` | 0.5, 0.6, 0.7, 0.8, 0.9 s | 1.0, 1.7 s |  |
| Ubuntu 26.04, with `--follow` | 0.6, 0.7, 0.8, 0.9, 1.1, 1.5 s | 0.9, 1.1 s |  |
| With `--follow`, and a database that writes 5 to 15 MB to its log each second | 0.6, 0.8, 0.9, 1.0, 1.1 s | 2.5, 4.8 s |  |
<!-- end -->

## On a real server

Until 30 December every landing of ours went to a Virtax that ran in a virtual machine itself. So we rented a server with nothing in between: an Intel Xeon E5-1620 v4 with 8 threads and 30 GiB of memory, in Lithuania. It had Ubuntu 26.04, Virtax 0.1.26 and Touchdown 0.1.1, and `systemd-detect-virt` says `none` there. The same tests ran on it as at GitHub, one after another through the night, and in the morning most of them again with two repairs: one that this night had led to, and one for [a lost packet](docs/ENGINEERING.md#the-first-packet-to-the-new-server-can-be-lost) that we had seen at GitHub. At the end seven of them ran once more, with Virtax 0.1.27 and what became Touchdown 0.1.2, and all seven went well, 30 kills among them. In all of these the old server is a virtual machine on that same server; in the [landing from a phone](#led-from-a-phone) it stood in another country.

- **The pause is short, and nearly all of it is the server's own start.** By Touchdown's own count, Debian 12 and 13 and Ubuntu 22.04 and 24.04 went over in 2.4 to 3.1 s, of which 2.0 to 2.7 s were the new server's start. Ubuntu 26.04 took 5.4 to 5.9 s, as it needs more than 5 s to start. All that Touchdown does meanwhile took less than half a second, and once 0.8 s.
- **What a busy database costs, and what helps.** With 300 MB that PostgreSQL had not written out yet, [nobody was served for 5.4 and 5.7 s](results/20261230T0306-metal-pause-busy-busy/results.txt). When Touchdown was told to have that written out right before, with `before`, [it was 2.3 and 2.4 s](results/20261230T0311-metal-pause-busy-before/results.txt).
- **160 of 160 kills ended right.** At a random moment of a landing we killed Touchdown (53 times), the receiver (31), the old server's power (31), the connection (24) or the new machine (21). 99 times the new server served in the end and 61 times the old one, always with every confirmed order.
- **Ten copies of a running server, and its people hardly noticed.** `touchdown fork` made ten copies out of one moment of a server that had just landed. Its people went [0.3 s without an order](results/20261230T0315-metal-forks-10/results.txt) meanwhile. Keeping that moment took 9.9 s, but the server went on meanwhile. The last copy ran a second later, and took its first order 12.1 s after the command. In [three](results/20261230T0901-metal-forks-10/results.txt) [more](results/20261230T0908-metal-forks-10/results.txt) [runs](results/20261230T0928-metal-forks-10/results.txt), the last with Virtax 0.1.27, people went 0.3, 0.4 and 0.3 s without an order. In our nested lab they had waited for 65 and 70 s.
- **What failed.** Three of these tests failed at first. Two were the tests' own fault: [a network left over from the one before](results/20261230T0218-metal-old-address-debian-13/correction.txt), and [a tool that wasn't there](results/20261230T0318-metal-lvm/correction.txt). The third showed [a real mistake in Touchdown](results/20261230T0319-metal-big-disk/correction.txt): a minute after a landing, a server with many visitors began to turn most of them away. [What was wrong, and what we did about it](docs/ENGINEERING.md#a-new-server-must-not-keep-a-list-that-the-old-one-did-not-have). With the repair such a server took 159 orders a second in the first half minute after its landing, and [158 four minutes later](results/20261230T0747-metal-big-disk/results.txt). Before, it had gone from about 150 to [between 4 and 51](results/20261230T0319-metal-big-disk/correction.txt).

## Led from a phone

On 30 December 2026 we moved a test server of ours with the Claude app on a phone. Claude Code ran on a machine at boxd and used Touchdown's MCP server. The old server stood in Amsterdam, and Virtax ran on the real server in Lithuania. Claude checked the server, copied it in 173 s and rehearsed once. Then it had to wait, because Touchdown only lands once the person has sent the name of the move themself.

Touchdown said that it had landed 5 minutes and 6 seconds after the first message. Nobody was served for 2.9 s, and the eight clients went 3.1 s without an order. Each of them had one request that got no answer. All 186,555 orders that they had seen confirmed were in the new server's database, each once. [This is the whole conversation](docs/phone-landing.txt). It isn't counted in the tables above.

It also showed us a mistake: the person had to answer three times. Claude asked in its own words first, and the phone cut off Touchdown's question, because Claude showed it as a block of code. Since then Touchdown tells the agent to leave the question to it, and gives it in a form that a phone shows in full. That came with version 0.1.2.

## A company's server

One server had nearly everything that a small company keeps on one machine: MariaDB, Redis, PostgreSQL and a web server, mail that waits to be sent, users, file rights and a 3 GB file that is mostly holes, a firewall, a timer, and three containers, of which one may do anything and one uses the server's own network. It moved in one go, and [all of it was as before](results/20261227T2209-boxd-company-debian-12/results.txt). After two of three such landings at boxd its orders then stopped for about 1.1 s every 2.9 s. At GitHub, on a machine that is less deep inside others, they did not stop once in the 18 s that we watched. We think that the host takes back memory slowly there, but have not proven it.

## Over the real internet

A rented server in Amsterdam moved to Virtax in Frankfurt, 14 ms away, three times, while eight clients ordered from it by its public address. The copy took four to five minutes, and about 200 orders a second came in all the time. At the landing the clients went 5.5, 5.3 and 5.6 s without an order, and then on at the same address. None of the 274,323 confirmed orders was lost ([first](results/20261228T0051-boxd-internet-ubuntu-24.04/results.txt), [second](results/20261228T0121-boxd-internet-ubuntu-24.04/results.txt) and [third](results/20261228T0207-boxd-internet-ubuntu-24.04/results.txt) time). Our Virtax machine has no public address, so a WireGuard link stood in between, and that showed us [a mistake](results/20261228T0038-boxd-internet-ubuntu-24.04/correction.txt): after the landing the old server passed on the packets of its own link too, which cut it. Touchdown now finds such a link and leaves it open.

## The landing in the video

The move in our video is a real one, filmed on 1 January 2027 with Virtax 0.1.29 on a real server that we rented in Lithuania, and it isn't counted in the tables above. A rented server in Amsterdam (Ubuntu 24.04, 2 processors, 2 GB of memory, a 12 GB disk) ran a test shop of ours on PostgreSQL. Five customers, which are a script in a real browser, ordered from it over the internet without a pause. It was moved with `--follow`. At the landing the page went 1.06 s without an order; Touchdown itself counted 0.7 s, as it cannot see the way to the customers. The video shows that second twice, the second time as a drawing of the same orders, three times slower. All 942 orders that the page had seen confirmed were in the new server's database, each once. Once before, in the minute and a half on film, the page had gone 1.3 s without an order by itself, and once more, five seconds after the landing, 1.1 s, as the first orders on the new server came more slowly. The page was opened anew between the two scenes that show it, so its count begins again. [This is all that Touchdown wrote](docs/video-landing.txt).

Two addresses in the picture need a word. The host in Amsterdam keeps its servers behind a shared address, so 10.3.245.3 is what the server itself is called there, and a WireGuard link joins it with the server in Lithuania. That one's public address is replaced in the picture by 203.0.113.7, from the range for examples.

Two scenes are older. The one in which Touchdown is killed is from 28 December, and from the moment the server is held until orders come again it's played three times slower. The landing from the phone is from 30 December, without `--follow`, and [these are its orders](#led-from-a-phone): 3.1 s without one. Where it's played faster, the picture says by how much.

## Run them yourself

**The tables, without a server.** Both tables above, and the one in the README, are written by a script from `site/tests.json`, which holds what every run wrote down. `git diff` should come back empty.

```bash
python3 -I site/table.py
git diff --stat
```

**On GitHub, with a real Virtax cluster.** Fork the repo, open **Actions**, pick **into virtax** and press **Run workflow**. Each test gets a runner with a server and a Virtax cluster of its own. To run only some of them, name them: `["rehearse", "agent debian-12"]`.

**On your own machine.** Use an empty Ubuntu 26.04 machine with KVM, 5 processors, 9 GB of memory and 50 GB of disk, as the scripts install Virtax and change its network. `bin` is the folder with the five built parts; the [workflow](.github/workflows/virtax.yml) shows how they're built and which packages the tests need.

```bash
sudo bash touchdown/test/world.sh 10
CARD=wan0 ADDRESS=203.0.113.1 bash gate/install.sh
bash touchdown/test/into-virtax.sh bin out
```

This installs Virtax 0.1.30, with which [all 24 tests passed](https://github.com/Pavilion-devs/touchdown/actions/runs/53108703523) on the morning of 1 January. On a boxd machine, versions from 0.1.27 on [need boxd's newer kernel](https://github.com/boxd-sh/virtax/issues/3104), which on 31 December only the machines in Frankfurt had. Anywhere else, put `VIRTAX_VERSION=0.1.26` in front.

| Test | What it does |
|---|---|
| `into-virtax.sh`, `rehearse.sh` | A landing from start to end, and a server that lacks things until they're put right |
| `old-address.sh` | People who know only the old address, on five systems, also with containers |
| `go-around.sh`, `kills.sh` | Landings that are called off, cut off or killed at a random moment |
| `settle.sh` | Asked how a landing ended, in the half second in which Virtax still writes it down |
| `stuck.sh` | A new server whose serial port, by which it says that it is ready, is stuck from the start |
| `starts.sh` | The same server landed again and again, to catch the one start in a thousand that is slow |
| `reboot.sh` | A landed server comes back when it restarts itself, whatever its programs left in its memory, and after its boot menu was made again |
| `byte.sh` | How a server gets to where it cannot restart itself without anybody's doing, if nothing keeps it from that |
| `follow.sh`, `follow-around.sh`, `follow-kills.sh` | Landings with `--follow`, where the new server's database follows the old one's: on five systems, with a busy database, called off, and killed |
| `company.sh` | The company's server |
| `words.sh`, `agent.sh` | A move as a person sees it, and one by a coding agent |
| `refused.sh` | Docker Hub refuses the image that our machines start from |
| `forks.sh` | Running copies out of one moment of a server that has landed, and that nobody takes one for the server |
| `internet.sh`, `internet-kills.sh` | A server that is somewhere else, landed or killed on the way. They need one, and a key to it |

The other folders have tests of their own in `*/test`: copying disks that never stand still, the fence, and making a copy fit for Virtax. The commands' unit tests need no server: `cargo test -p touchdown`.

# Tests

These are all runs since the first landing, so also those of earlier versions; the times further down are of the present one. Every number comes from a run that you can look up: on [GitHub](https://github.com/Pavilion-devs/touchdown/actions), or in [`results`](results) for those on machines that we rented at [boxd](https://boxd.sh). Runs that failed are there too. When somebody [lands a server themself](JUDGE.md#land-a-server-yourself), that isn't counted.

You can also click through all of them at [usetouchdown.xyz/tests](https://usetouchdown.xyz/tests/).

## Everything together

<!-- measured -->
| What | How often | How it ended |
| - | - | - |
| A server lands on real Virtax while eight clients order without a pause | 288 landings | 8,452,534 confirmed orders, none lost, no number given twice |
| Something is killed at a random moment of a landing: our program on the old server, its watchdog, the connection, the receiver, or the server's power | 1,544 kills | 1,540 times exactly one server had the say, with every confirmed order. After a loss of power that is told by a person. Four early ones showed two mistakes: a server that served said that it did not know, and our question how it had ended got no answer. Since both are mended, 1,380 in a row were right |
| The same with a whole landing on real Virtax, and the new machine too | 255 kills | 250 times the same. Once the receiver was gone, and Touchdown waited for it for over two minutes without a word, while the old server served. Twice the new server had been switched off right after the landing, and Touchdown said that it serves. Twice the old server lost its power, and nobody served until a person decided, although Touchdown could have known. Since all three are mended, 128 in a row were right |
| The copy is compared with the disk byte by byte, while programs had written to it as fast as they could | 145 times | 144 the same, 1 not compared because of a mistake in our first test |
| A copy is taken in the middle of all that, and checked | 372 copies | All file systems clean, all confirmed writes there. 140 of them were started, with a sound database. 2 more could not be checked, because of a mistake in our test |
<!-- end -->

## How long people wait

The longest that the clients went without an order, with a database that takes orders all the time. Each number is one landing. Touchdown's own count, as in the recording above, is a little shorter, because it cannot see the way to the clients:

<!-- pauses -->
| | At GitHub | At boxd, in a machine inside a machine inside a machine |
| - | - | - |
| Debian 12 | 2.2, 2.4, 2.6, 2.7, 2.8, 2.9, 3.0, 3.1, 3.3, 3.4, 3.7 s | 3.8, 4.0, 4.1, 4.2, 4.3, 4.4, 4.5, 4.6, 5.2, 5.4, 6.2 s |
| Debian 13 | 2.9, 3.0, 3.2, 3.8 s | 6.4, 7.4, 8.4 s |
| Ubuntu 22.04 | 2.6, 3.0, 3.1, 3.3, 3.5, 3.7, 4.9 s | 5.5, 5.9, 6.2 s |
| Ubuntu 24.04 | 2.6, 2.7, 3.1, 3.2, 3.9, 4.0, 4.2, 4.7 s | 6.3, 6.5, 7.4, 10.5 s |
| Ubuntu 26.04 | 5.4, 5.7, 5.9, 6.8, 6.9 s | 8.9, 9.4, 10.0 s |
| Ubuntu Server 24.04 with LVM, as its own installer makes it |  | 5.9, 6.0 s |
| Debian 12, the shop in containers | 3.6, 3.7, 3.8, 4.1, 4.2, 4.5, 4.7, 4.8 s | 6.9, 7.7 s |
| The company's server | 4.2, 5.1, 5.3, 6.0, 6.1, 6.7 s | 8.4, 9.1 s |
| 40 GiB, of which 10 MiB are written each second |  | 5.6 s |
| 64 GiB, of which 22 MiB are written each second |  | 41.1 s |
| A rented server at a hosting company in Amsterdam, over the internet |  | 5.3, 5.5, 5.6 s |
<!-- end -->

## A company's server

One server had nearly everything that a small company keeps on one machine: MariaDB, Redis, PostgreSQL and a web server, mail that waits to be sent, users, file rights and a 3 GB file that is mostly holes, a firewall, a timer, and three containers, of which one may do anything and one uses the server's own network. It moved in one go, and [all of it was as before](results/20261227T2209-boxd-company-debian-12/results.txt). After two of three such landings at boxd its orders then stopped for about 1.1 s every 2.9 s. At GitHub, on a machine that is less deep inside others, they did not stop once in the 18 s that we watched. We think that the host takes back memory slowly there, but have not proven it.

## Over the real internet

A rented server in Amsterdam moved to Virtax in Frankfurt, 14 ms away, three times, while eight clients ordered from it by its public address. The copy took four to five minutes, and about 200 orders a second came in all the time. At the landing the clients went 5.5, 5.3 and 5.6 s without an order, and then on at the same address. None of the 274,323 confirmed orders was lost ([first](results/20261228T0051-boxd-internet-ubuntu-24.04/results.txt), [second](results/20261228T0121-boxd-internet-ubuntu-24.04/results.txt) and [third](results/20261228T0207-boxd-internet-ubuntu-24.04/results.txt) time). Our Virtax machine has no public address, so a WireGuard link stood in between, and that showed us [a mistake](results/20261228T0038-boxd-internet-ubuntu-24.04/correction.txt): after the landing the old server passed on the packets of its own link too, which cut it. Touchdown now finds such a link and leaves it open.

## The landing in the video

The move in our video is a real one, filmed on 28 December 2026 with Virtax 0.1.25, and it isn't counted in the tables above. A rented server in Amsterdam (Ubuntu 24.04, 2 processors, 2 GB of memory, a 12 GB disk) ran a test shop of ours on PostgreSQL. Five customers, which are a script in a real browser, ordered from it over the internet without a pause. The page went 7.8 s without an order; Touchdown itself counted 7.5 s, as it cannot see the way to the customers. All 5,896 orders that the page had seen confirmed were in the new server's database, each once. [This is all that Touchdown wrote](docs/video-landing.txt).

Two addresses in the picture look like those of a lab, and here is why. The host in Amsterdam keeps its servers behind a shared address, so 10.3.245.3 is what the server itself is called there. Our Virtax runs in a machine that we rent in Frankfurt and that has no public address, so its own address is from the range for examples (203.0.113.1), and a WireGuard link joins the two. In the scene where Touchdown is killed you see another run from the same day, and the time between the kill and the next order is played three times slower.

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

| Test | What it does |
|---|---|
| `into-virtax.sh`, `rehearse.sh` | A landing from start to end, and a server that lacks things until they're put right |
| `old-address.sh` | People who know only the old address, on five systems, also with containers |
| `go-around.sh`, `kills.sh` | Landings that are called off, cut off or killed at a random moment |
| `company.sh` | The company's server |
| `words.sh`, `agent.sh` | A move as a person sees it, and one by a coding agent |
| `refused.sh` | Docker Hub refuses the image that our machines start from |
| `forks.sh` | Running copies out of one moment of a server that has landed, and that nobody takes one for the server |
| `internet.sh`, `internet-kills.sh` | A server that is somewhere else, landed or killed on the way. They need one, and a key to it |

The other folders have tests of their own in `*/test`: copying disks that never stand still, the fence, and making a copy fit for Virtax. The commands' unit tests need no server: `cargo test -p touchdown`.

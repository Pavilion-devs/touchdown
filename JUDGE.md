# Judging Touchdown in 2 minutes

Everything below works in your browser. There's nothing to install, and you need no server and no key. The replays are recordings of real landings on a real Virtax cluster, played at real speed.

There's also a [demo video of 2:38 on YouTube](https://youtu.be/_JJmG5o2wQI). It was made on 28 December, and more tests ran since, so the numbers here are higher.

## The path

1. **[Replay](https://usetouchdown.xyz/replay/): press Play.** A Debian 12 server with PostgreSQL lands on Virtax while eight clients order from it. The orders stop on the old server and go on at the new one 4.0 seconds later. All 77,131 orders that the old server had confirmed came along.
2. **Pick "Kill Touchdown".** In the middle of a landing, the program is killed. The old server goes on by itself after 0.6 seconds, and no order is lost.
3. **[Tests](https://usetouchdown.xyz/tests/).** Every test we ran, with the failed ones in red. Pick a red one to read what was wrong. The chart shows each kill at the moment it came, and how it ended.
4. **[A run on GitHub](https://github.com/Pavilion-devs/touchdown/actions/runs/52710095758).** Fifteen tests with real Virtax 0.1.27, each on a runner of its own, all passed.
5. **[Architecture](https://usetouchdown.xyz/architecture/).** Which part runs where, and how a landing goes.

## Land a server yourself

This is no recording. GitHub gives you a machine with a live server and a Virtax cluster on it, and you press the buttons. It takes 5 to 20 minutes, most of it waiting, and you need only a GitHub account.

1. [Fork the repository](https://github.com/Pavilion-devs/touchdown/fork), open *Actions* in your fork, and allow workflows there.
2. Pick *land a server yourself*, press *Run workflow*, and open the run. Its page shows a link as soon as Cloudflare gives one: mostly within three or four minutes, but on a slow day it took 13. The server is made ready meanwhile, so nothing is stuck. If there is no link after 15 minutes, the run presses the buttons itself, and its page says what came of it.
3. Place an order. Then press *Land it, and kill Touchdown halfway*: the old server goes on by itself, with your order.
4. Press *Land it*. Your orders are on the new server now, and the old address still works.

The link is a free tunnel by Cloudflare, under [its terms](https://www.cloudflare.com/website-terms/). Whoever has it can press the buttons, until the run ends by itself.

## If you'd rather read code

- [`agent/ebpf/src/main.rs`](agent/ebpf/src/main.rs) sees every write to the disk, in the old server's kernel.
- [`agent/src/copier.rs`](agent/src/copier.rs) makes one moment out of a disk that never stands still.
- [`agent/src/fence.rs`](agent/src/fence.rs) sees to it that the two servers never both serve.
- [`touchdown/src/landing.rs`](touchdown/src/landing.rs) lands a server on Virtax, or goes around.

[docs/ENGINEERING.md](docs/ENGINEERING.md) goes through a landing step by step: who serves, what Virtax does, and what happens if everything is killed right there. Then it says what was hard, and what we did.

## Also worth a look

- **[A landing led from a phone](TESTS.md#led-from-a-phone):** we asked for it in the Claude app, and 5 minutes and 6 seconds later our test server ran on Virtax. Its clients went 3.1 s without an order. [The whole conversation](docs/phone-landing.txt) shows how Touchdown made the agent wait for a person.
- **[A night on a real server](TESTS.md#on-a-real-server), with no virtual machine under Virtax:** 142 landings, 160 of 160 kills ended right, and ten copies of a running server while its people went 0.3 to 0.4 s without an order. It also showed a mistake: a minute after its landing, a busy server began to turn visitors away. That's mended in 0.1.2.
- **[A whole move as it was printed](results/20261227T2343-boxd-words-debian-12/words.txt):** the first rehearsal finds a service that somebody once started by hand, one line puts it right, and the server lands.
- **[A move over MCP](results/20261228T0515-boxd-agent-debian-12/results.txt), as a coding agent would do it:** a test plays the agent, and gets everything done but the landing. For that, Touchdown asks the person.
- **[A mistake that a move over the internet showed](results/20261228T0038-boxd-internet-ubuntu-24.04/correction.txt):** what went wrong, and what we changed.

To move a server of your own, see [Try it](README.md#try-it).

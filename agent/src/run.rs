use std::collections::VecDeque;
use std::io::{self, BufRead, Read, Write};
use std::net::ToSocketAddrs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use touchdown_wire::{MOST_DATA, seal};

use crate::copier::{Copier, Cut, Dial, Disk, Doubts, Freezer, Marks, Rules};
use crate::freezer::{self, Filesystems};
use crate::link::Receiver;
use crate::server::{Device, Server};
use crate::tracker::Tracker;

const USAGE: &str = "usage:
  touchdown-agent check PATH
      whether the disk that PATH is on can be copied while the server runs
  touchdown-agent copy PATH --to HOST:PORT --disk NAME [--audit MIB_A_SECOND] [--hold SECONDS]
      copies it to the disk NAME of the receiver. The first line on standard input is the key of the move, 64
      hexadecimal digits, which the receiver has too. Then, for each line:
        cut    makes the copy the disk as it is at one moment, and sends nothing more until `go`
        go     goes on after a cut
        land   as `cut`, and holds the server's writes until `thaw`, or for --hold seconds
        thaw   lets the server go on, and goes on copying
        stop   ends, as the end of the input does";

pub fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let ran = match words.as_slice() {
        ["watchdog", ..] => freezer::watchdog(&args[1..]),
        ["check", path] => check(path.into()),
        ["copy", path, options @ ..] => Options::read(options).and_then(|options| copy(path.into(), &options)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Err(why) = ran {
        say(json!({"event": "failed", "why": format!("{why:#}")}));
        eprintln!("touchdown-agent: {why:#}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

struct Options {
    to: String,
    disk: String,
    /// How many bytes a second to read again to look for writes that went unseen.
    audit: u64,
    hold: Duration,
}

impl Options {
    fn read(words: &[&str]) -> Result<Self> {
        let (mut to, mut disk, mut audit, mut hold) = (None, None, 64, 60);
        let mut words = words.iter();
        while let Some(word) = words.next() {
            let value = words.next().with_context(|| format!("{word} needs a value\n{USAGE}"))?;
            match *word {
                "--to" => to = Some((*value).to_owned()),
                "--disk" => disk = Some((*value).to_owned()),
                "--audit" => audit = value.parse()?,
                "--hold" => hold = value.parse()?,
                _ => bail!("there is no {word}\n{USAGE}"),
            }
        }
        Ok(Self {
            to: to.context(USAGE)?,
            disk: disk.context(USAGE)?,
            audit: audit << 20,
            hold: {
                ensure!((1..=600).contains(&hold), "a server can be held for 1 to 600 seconds");
                Duration::from_secs(hold)
            },
        })
    }
}

fn say(event: Value) {
    let mut to = io::stdout().lock();
    // Whoever listened is gone, which the end of the input says too.
    let _ = writeln!(to, "{event}").and_then(|()| to.flush());
}

fn check(path: PathBuf) -> Result<()> {
    let server = Server::find(&path)?;
    let mut tracker = Tracker::start(&server)?;
    tracker.check(&server)?;
    say(about(&server));
    Ok(())
}

fn about(server: &Server) -> Value {
    let mounts: Vec<Value> = server
        .mounts
        .iter()
        .map(|mount| json!({"at": mount.at, "kind": mount.kind, "starts": mount.starts, "freezes": mount.freezes}))
        .collect();
    json!({"event": "found", "disk": server.name, "size": server.size, "mounts": mounts, "swaps": server.swaps})
}

fn copy(path: PathBuf, options: &Options) -> Result<()> {
    // Not among the words of the command, where every user of the server could see it.
    let mut key = String::new();
    io::stdin().lock().read_line(&mut key)?;
    let key = seal::key(&key).context("the first line of the input")?;
    let server = Server::find(&path)?;
    say(about(&server));
    ensure!(
        server.swaps.is_empty(),
        "swap is in use on this disk ({}), and a freeze does not hold it back: turn it off with `swapoff -a`",
        server.swaps.join(", ")
    );
    // The agent would wait for its own freeze.
    ensure!(
        !server.has(&io::stdout())? && !server.has(&io::stderr())?,
        "the output goes to a file on the disk that is copied: send it elsewhere"
    );
    let mut freezer = Filesystems::new(&server)?;
    freezer::stay_in_memory()?;
    let mut tracker = Tracker::start(&server)?;
    tracker.check(&server)?;
    say(json!({"event": "tracking"}));

    let mut id = [0; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut id)?;
    let receiver = Receiver {
        // Looked up once, and not in a freeze, when the server may be unable to answer.
        addresses: options.to.to_socket_addrs().with_context(|| options.to.clone())?.collect(),
        key,
        id,
        disk: options.disk.clone(),
        size: server.size,
        patience: Duration::from_secs(120),
    };
    let rules = Rules::default();
    let mut copier = Copier::new(Device::open(&server)?, tracker, receiver, rules)?;
    say(json!({"event": "linked"}));

    let mut orders = Orders::listen();
    let mut told = Instant::now();
    let began = Instant::now();
    // The first round of a large disk takes hours, so an order to stop does not wait for its end.
    let mut stopped = false;
    let round = copier.round(&mut |done, of| {
        stopped = orders.stopped();
        ensure!(!stopped, "told to stop");
        if told.elapsed() > Duration::from_secs(1) {
            told = Instant::now();
            say(json!({"event": "progress", "done": done, "of": of}));
        }
        Ok(())
    });
    if stopped {
        return Ok(());
    }
    let round = round?;
    say(json!({"event": "copied", "sent": round.sent, "seconds": began.elapsed().as_secs_f32()}));

    let mut state = State {
        copier,
        freezer: &mut freezer,
        orders,
        audit: options.audit,
        hold: options.hold,
        cuts: 0,
        doubts: Doubts::default(),
    };
    state.follow()
}

/// What `touchdown` says, a line each.
struct Orders {
    from: mpsc::Receiver<String>,
    /// Heard before their time, and kept for then.
    early: VecDeque<String>,
}

impl Orders {
    fn listen() -> Self {
        let (to, from) = mpsc::channel();
        thread::spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                if to.send(line.trim().to_owned()).is_err() {
                    return;
                }
            }
        });
        Self {
            from,
            early: VecDeque::new(),
        }
    }

    /// Whether there was an order to stop, or the input has ended. Other orders are kept for later.
    fn stopped(&mut self) -> bool {
        loop {
            match self.from.try_recv() {
                Ok(order) if order == "stop" => return true,
                Ok(order) => self.early.push_back(order),
                Err(why) => return why == TryRecvError::Disconnected,
            }
        }
    }

    /// The next order, or none when it takes longer than `wait`. The end of the input is an order to stop.
    fn next(&mut self, wait: Duration) -> Option<String> {
        if let Some(order) = self.early.pop_front() {
            return Some(order);
        }
        match self.from.recv_timeout(wait) {
            Ok(order) => Some(order),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some("stop".into()),
        }
    }

    /// Waits for one order, and answers whether it came before the one to stop.
    fn wait_for(&mut self, order: &str) -> bool {
        loop {
            match self.next(Duration::from_secs(3600)) {
                Some(heard) if heard == order => return true,
                Some(heard) if heard == "stop" => return false,
                Some(heard) => say(json!({"event": "ignored", "order": heard, "waiting_for": order})),
                None => {}
            }
        }
    }
}

struct State<'a, D, M, T: Dial> {
    copier: Copier<D, M, T>,
    freezer: &'a mut Filesystems,
    orders: Orders,
    audit: u64,
    hold: Duration,
    cuts: u32,
    doubts: Doubts,
}

impl<D: Disk, M: Marks, T: Dial> State<'_, D, M, T> {
    fn follow(&mut self) -> Result<()> {
        let mut audited = Instant::now();
        let mut rounds = Instant::now();
        loop {
            // As often as the audit wants to read, and at least once a second.
            let pace = MOST_DATA as f64 / self.audit.max(1) as f64;
            let wait = Duration::from_secs_f64(pace.min(1.0));
            match self.orders.next(wait).as_deref() {
                Some("cut") => {
                    let cut = self.copier.cut(self.freezer, false)?;
                    self.report("cut", &cut);
                    if !self.orders.wait_for("go") {
                        return Ok(());
                    }
                }
                Some("land") => {
                    if !self.land()? {
                        return Ok(());
                    }
                }
                Some("stop") => return Ok(()),
                Some(other) => say(json!({"event": "ignored", "order": other})),
                None => {
                    if self.audit > 0 && self.copier.audit()? {
                        say(json!({"event": "audited", "seconds": audited.elapsed().as_secs_f32(),
                            "left_out": self.copier.doubts()?.left_out}));
                        audited = Instant::now();
                    }
                    if rounds.elapsed() > Duration::from_secs(1) {
                        let began = Instant::now();
                        let round = self.copier.round(&mut |_, _| Ok(()))?;
                        let now = self.copier.doubts()?;
                        if now != self.doubts {
                            self.doubts = now;
                            say(json!({"event": "doubt", "left_out": now.left_out, "raw": now.raw,
                                "raw_flags": now.raw_flags, "overflowed": now.overflowed}));
                        }
                        if round.marked > 0 {
                            say(json!({"event": "round", "chunks": round.marked, "sent": round.sent,
                                "seconds": began.elapsed().as_secs_f32()}));
                        }
                        rounds = Instant::now();
                    }
                }
            }
        }
    }

    /// Answers whether to go on afterwards.
    fn land(&mut self) -> Result<bool> {
        self.copier.rules.longest_freeze = self.hold;
        let cut = self.copier.cut(self.freezer, true);
        self.copier.rules.longest_freeze = Rules::default().longest_freeze;
        self.report("landed", &cut?);
        let go_on = self.orders.wait_for("thaw");
        let held = self.freezer.thaw()?;
        say(json!({"event": "thawed", "held": held}));
        Ok(go_on)
    }

    fn report(&mut self, event: &str, cut: &Cut) {
        self.cuts += 1;
        let hash: String = cut.hash.iter().map(|byte| format!("{byte:02x}")).collect();
        say(json!({"event": event, "cut": self.cuts, "frozen_ms": cut.frozen.as_secs_f64() * 1e3,
            "left": cut.left, "tries": cut.tries, "why": cut.why, "hash": hash, "sent": self.copier.sent()}));
    }
}

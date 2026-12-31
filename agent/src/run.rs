use std::collections::VecDeque;
use std::io::{self, BufRead, Read};
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use touchdown_wire::mapper::{self, Volume};
use touchdown_wire::tunnel::{self, End};
use touchdown_wire::{MOST_DATA, seal};

use crate::copier::{Copier, Cut, Dial, Disk, Doubts, Freezer, Marks, NoWay, Patience, Rules, TooMuch};
use crate::fence::{self, Decision, Fence, Settled};
use crate::follow::{Following, NotNow};
use crate::freezer::{self, Filesystems};
use crate::link::Receiver;
use crate::say;
use crate::server::{Device, Server};
use crate::tracker::Tracker;
use crate::way;

const USAGE: &str = "usage:
  touchdown-agent check PATH
      whether the disk that PATH is on can be copied while the server runs
  touchdown-agent copy PATH --to HOST:PORT --disk NAME [--audit MIB_A_SECOND] [--hold SECONDS] [--at-most MBIT_A_SECOND]
      copies it to the disk NAME of the receiver. The first line on standard input is the key of the move, 64
      hexadecimal digits, which the receiver has too. Then, for each line:
        cut    makes the copy the disk as it is at one moment, and sends nothing more until `go`
        go     goes on after a cut
        land   as `cut`, and holds the server's writes until `thaw`, or for --hold seconds
        thaw   lets the server go on, and goes on copying
        leave SECONDS [NAME]
               as `land`, for so long at the most, and with a fence in place around the server, which is kept as that of
               the move NAME
        follow has the new server's PostgreSQL follow the one here from the copy on that is made now, as with `cut`
        unfollow
               ends that
        switch SECONDS [NAME]
               as `leave`, but the server's writes are not held and nothing more is copied: the PostgreSQL that follows is
               told to take over
        tunnel END
               has `leave` prepare to pass people on to the new server by a tunnel, whose end is END in JSON
        commit after `leave`: raises the fence for good, so that another can take the server's place. If the server had
               been let go before, it stays as it is, as after `thaw`
        opened after `commit`: the new server can be reached. Has the people who still come here passed on to it, ends the
               connections that they have, and then the agent
        before WORDS
               has a shell run WORDS before each time that the server is held from now on. If that fails, it is not held.
               Without WORDS nothing is run any more
        stop   ends, as the end of the input does
  touchdown-agent settle [alone]
      finds out whether a landing was committed, and calls it off if it was not. A server that stopped in the middle of
      one may not know, and stays fenced. With `alone` nobody serves in its place, and the fence goes in any case
  touchdown-agent moved
      after a landing that is known to be committed: sees to it that this server knows too, and passes people on
  touchdown-agent visitors
      how many still came to this server since it moved, and when the last one did
  touchdown-agent fence SSH_CONNECTION
      raises the fence when a server starts that had moved, or was about to when it stopped
  touchdown-agent way SSH_CONNECTION
      passes people on when a server starts that had moved";

pub fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let ran = match words.as_slice() {
        ["watchdog", own, ..] => freezer::watchdog(own, &args[2..]),
        ["check", path] => check(path.into()),
        ["settle"] => settle(false),
        ["settle", "alone"] => settle(true),
        ["moved"] => moved(),
        ["visitors"] => visitors(),
        ["fence", ssh] => {
            // The server must not go on without its fence, whoever is at it.
            let _one = fence::only_one();
            fence::at_start(ssh)
        }
        ["way", ssh] => pass_on(ssh).map(drop),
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
    /// How many bytes a second to send at the most while the server serves.
    most: Option<u32>,
}

impl Options {
    fn read(words: &[&str]) -> Result<Self> {
        let (mut to, mut disk, mut audit, mut hold, mut most) = (None, None, 64, 60, None);
        let mut words = words.iter();
        while let Some(word) = words.next() {
            let value = words.next().with_context(|| format!("{word} needs a value\n{USAGE}"))?;
            match *word {
                "--to" => to = Some((*value).to_owned()),
                "--disk" => disk = Some((*value).to_owned()),
                "--audit" => audit = value.parse()?,
                "--hold" => hold = value.parse()?,
                "--at-most" => most = Some(value.parse::<u32>()?),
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
            most: match most {
                Some(mbit @ 1..=30_000) => Some(mbit * 125_000),
                Some(_) => bail!("--at-most is from 1 to 30000 Mbit/s"),
                None => None,
            },
        })
    }
}

fn settle(alone: bool) -> Result<()> {
    say(match fence::settle(alone)? {
        Settled::Moved => json!({"event": "settled", "how": "moved", "of": fence::whose()}),
        Settled::Stays => json!({"event": "settled", "how": "stays"}),
        Settled::Unsure => json!({"event": "settled", "how": "unsure", "of": fence::whose()}),
    });
    Ok(())
}

/// Has people passed on who come to this server, if that was wanted, and ends the connections that they still have.
fn pass_on(ssh: &str) -> Result<Value> {
    // Those who wait for an answer from here find out, and come again.
    let bye = || way::say_goodbye(ssh).unwrap_or(0);
    let Some(end) = fence::kept()? else {
        return Ok(json!({"event": "way_on", "wanted": false, "ended": bye()}));
    };
    if !way::there() {
        way::build(&end, ssh)?;
    }
    let met = way::open(&end)?;
    Ok(json!({"event": "way_on", "wanted": true, "met": met, "to": end.to, "ended": bye()}))
}

/// That nobody is passed on does not change how the landing ended, so it is told as what it is.
fn say_pass_on(ssh: &str) {
    say(pass_on(ssh).unwrap_or_else(|why| json!({"event": "no_way_on", "why": format!("{why:#}")})));
}

fn moved() -> Result<()> {
    fence::moved()?;
    say(json!({"event": "left"}));
    say_pass_on(&std::env::var("SSH_CONNECTION").unwrap_or_default());
    Ok(())
}

fn visitors() -> Result<()> {
    ensure!(way::there(), "this server passes nobody on");
    /// More than that nobody reads. Every public address is looked at by strangers all the time.
    const NAMED: usize = 20;
    let (number, last, all) = way::visitors()?;
    let met = tunnel::state()?.unwrap_or_default().met;
    let (counted_for, anew) = way::counted_for();
    let who: Vec<Value> = all
        .iter()
        .take(NAMED)
        .map(|who| json!({"from": who.from, "connections": who.connections, "seconds_ago": who.seconds_ago}))
        .collect();
    say(json!({"event": "visitors", "number": number, "seconds_ago": last, "met": met, "who": who,
        "others": all.len().saturating_sub(NAMED), "counted_for": counted_for, "anew": anew}));
    Ok(())
}

fn not_fenced() -> Result<()> {
    ensure!(
        Fence::there()?.is_none(),
        "this server is fenced, as it moved or was about to: `touchdown settle` finds out which"
    );
    Ok(())
}

fn check(path: PathBuf) -> Result<()> {
    not_fenced()?;
    let server = Server::find(&path)?;
    let mut tracker = Tracker::start(&server)?;
    tracker.check(&server)?;
    say(about(&server)?);
    Ok(())
}

fn about(server: &Server) -> Result<Value> {
    let mounts: Vec<Value> = server
        .mounts
        .iter()
        .map(|mount| {
            let starts = mount.pieces.first().map(|piece| piece.on_disk);
            json!({"at": mount.at, "kind": mount.kind, "starts": starts, "freezes": mount.freezes})
        })
        .collect();
    let volumes = server.volumes.iter().map(|volume| Ok(Volume { paths: mapper::paths(volume)?, ..volume.clone() }));
    let volumes: Vec<Volume> = volumes.collect::<Result<_>>().context("the names of the volumes of LVM")?;
    Ok(json!({"event": "found", "disk": server.name, "size": server.size, "mounts": mounts, "volumes": volumes,
        "swaps": server.swaps}))
}

fn copy(path: PathBuf, options: &Options) -> Result<()> {
    // Not among the words of the command, where every user of the server could see it.
    let mut key = String::new();
    io::stdin().lock().read_line(&mut key)?;
    let key = seal::key(&key).context("the first line of the input")?;
    not_fenced()?;
    let server = Server::find(&path)?;
    say(about(&server)?);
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
    // Looked up once, and not in a freeze, when the server may be unable to answer. The fence lets one through of each
    // kind.
    let mut to: Vec<SocketAddr> = options.to.to_socket_addrs().with_context(|| options.to.clone())?.collect();
    to.sort_by_key(SocketAddr::is_ipv6);
    to.dedup_by_key(|at| at.is_ipv6());
    // Before anything is copied, as a way there that ends in the landing would be found out only then.
    for at in &to {
        way::carrier(at.ip())?;
    }
    let mut orders = Orders::listen();
    let receiver = Receiver {
        addresses: to.clone(),
        key,
        id,
        disk: options.disk.clone(),
        size: server.size,
        most: options.most,
        met: false,
        lost: None,
        stop: Arc::clone(&orders.stop),
        lands: Arc::clone(&orders.lands),
    };
    let rules = Rules::default();
    let mut copier = match Copier::new(Device::open(&server)?, tracker, receiver, rules) {
        Err(why) if why.is::<NoWay>() && orders.stopped() => return Ok(()),
        linked => linked?,
    };
    say(json!({"event": "linked"}));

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
    if stopped || orders.stopped() {
        return Ok(());
    }
    let round = round?;
    say(json!({"event": "copied", "sent": round.sent, "seconds": began.elapsed().as_secs_f32()}));

    let mut state = State {
        server: &server,
        key,
        following: None,
        copier,
        freezer: &mut freezer,
        orders,
        audit: options.audit,
        hold: options.hold,
        receiver: to,
        before: String::new(),
        tunnel: None,
        cuts: 0,
        doubts: Doubts::default(),
    };
    match state.follow() {
        // It was told so while it looked for the receiver.
        Err(why) if why.is::<NoWay>() && state.orders.stopped() => Ok(()),
        ended => ended,
    }
}

/// What `touchdown` says, a line each.
struct Orders {
    from: mpsc::Receiver<String>,
    /// Heard before their time, and kept for then.
    early: VecDeque<String>,
    /// Whether one of them was to stop, for whoever cannot look at the orders just then.
    stop: Arc<AtomicBool>,
    /// Whether one of them was to land with a fence, and has not begun.
    lands: Arc<AtomicBool>,
}

impl Orders {
    fn listen() -> Self {
        let (to, from) = mpsc::channel();
        let (stop, lands) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (told, wanted) = (Arc::clone(&stop), Arc::clone(&lands));
        thread::spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                let order = line.trim().to_owned();
                let stop = order == "stop";
                let lands = order.starts_with("leave ") || order.starts_with("switch ");
                if to.send(order).is_err() {
                    return;
                }
                // Only now, so that who hears of it here finds the order too.
                if stop {
                    told.store(true, Ordering::Release);
                }
                if lands {
                    wanted.store(true, Ordering::Release);
                }
            }
            // The end of the input is an order to stop too.
            drop(to);
            told.store(true, Ordering::Release);
        });
        Self { from, early: VecDeque::new(), stop, lands }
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

    /// Whether nothing else was asked for meanwhile, which calls a landing off. An order to stop still counts after that.
    fn none(&mut self) -> Result<()> {
        let heard = self.next(Duration::ZERO);
        if heard.as_deref() == Some("stop") {
            self.early.push_front("stop".into());
        }
        ensure!(heard.is_none(), "told to go around");
        Ok(())
    }

    /// Waits for one order, and answers whether it came before the one to stop.
    fn wait_for(&mut self, order: &str) -> bool {
        // What cannot be left out, but can wait until then.
        let mut later = Vec::new();
        loop {
            match self.next(Duration::from_secs(3600)) {
                Some(heard) if heard == order => {
                    later.into_iter().rev().for_each(|order| self.early.push_front(order));
                    return true;
                }
                Some(heard) if heard == "stop" => return false,
                Some(heard) if heard == "unfollow" || heard.starts_with("before") => later.push(heard),
                Some(heard) => say(json!({"event": "ignored", "order": heard, "waiting_for": order})),
                None => {}
            }
        }
    }
}

/// How a landing ended.
enum Left {
    /// Another takes the server's place.
    Moved,
    Stays,
    /// It stays too, and nothing more is to be done.
    Stopped,
    /// It had been let go before.
    TooLate,
}

struct State<'a, D, M, T: Dial> {
    server: &'a Server,
    key: seal::Key,
    /// There while the new server's database follows the one here.
    following: Option<Following>,
    copier: Copier<D, M, T>,
    freezer: &'a mut Filesystems,
    orders: Orders,
    audit: u64,
    hold: Duration,
    receiver: Vec<SocketAddr>,
    /// What a shell runs before each time that the server is held.
    before: String,
    /// This server's end of a tunnel to the new one, if people are to be passed on.
    tunnel: Option<End>,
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
                Some("follow") if !self.begins_to_follow() => {}
                Some("unfollow") => self.following = None,
                Some("cut" | "land") if !self.ready()? => {}
                Some("follow") if !self.ready()? => self.following = None,
                Some("cut" | "follow") => {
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
                Some(order) if order.starts_with("leave ") || order.starts_with("switch ") => {
                    let (kind, words) = order.split_once(' ').unwrap_or_default();
                    let (longest, name) = words.trim().split_once(' ').unwrap_or((words.trim(), ""));
                    let longest = longest.parse().context("how long to leave for")?;
                    if !self.leave(Duration::from_secs(longest), name, kind == "switch")? {
                        return Ok(());
                    }
                }
                Some(order) if order == "before" || order.starts_with("before ") => {
                    order["before".len()..].trim().clone_into(&mut self.before);
                }
                Some(order) if order.starts_with("tunnel ") => {
                    let mut end: End = serde_json::from_str(&order["tunnel ".len()..]).context("the tunnel's end")?;
                    // Looked up now, as this server cannot ask for it once it is fenced.
                    let far = way::far(&end)?;
                    (end.to, end.carrier) = (far.to_string(), way::carrier(far.ip())?);
                    self.tunnel = Some(end);
                }
                Some(other) => say(json!({"event": "ignored", "order": other})),
                None => {
                    match self.following.as_mut().map(Following::has_come) {
                        Some(Ok(true)) => say(json!({"event": "following"})),
                        Some(Err(why)) => {
                            self.following = None;
                            say(json!({"event": "not_following", "why": format!("{why:#}")}));
                        }
                        _ => {}
                    }
                    if self.audit > 0 && self.copier.audit()? {
                        say(json!({"event": "audited", "seconds": audited.elapsed().as_secs_f32(),
                            "left_out": self.copier.doubts()?.left_out}));
                        audited = Instant::now();
                    }
                    if rounds.elapsed() > Duration::from_secs(1) {
                        let began = Instant::now();
                        let round = match self.copier.round(&mut |_, _| Ok(())) {
                            // That goes around, and the copy goes on after it as before.
                            Err(why) if why.is::<NoWay>() && self.orders.lands.load(Ordering::Acquire) => continue,
                            round => round?,
                        };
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

    /// Has PostgreSQL keep its log for the new server, which comes from the next copy. Says so if that cannot be.
    fn begins_to_follow(&mut self) -> bool {
        self.following = None;
        match Following::begin(self.server, &self.receiver, &self.key) {
            Ok(following) => self.following = Some(following),
            Err(why) => say(json!({"event": "unable", "why": format!("{why:#}")})),
        }
        self.following.is_some()
    }

    /// Runs what the user wants to have done before the server is held, such as that a database writes out what it has, so
    /// that it has less to recover in the copy. People are still served meanwhile.
    fn before(&self) -> Result<()> {
        if self.before.is_empty() {
            return Ok(());
        }
        let began = Instant::now();
        // `timeout` is there wherever a shell is, and nothing else goes on until this ends.
        let mut shell = Command::new("timeout");
        shell.args(["60", "/bin/sh", "-c", &self.before]).current_dir("/").stdin(Stdio::null());
        let ran = shell.output().context("there is no `timeout` on this server")?;
        let said = [ran.stdout, ran.stderr].concat();
        let said = String::from_utf8_lossy(&said);
        let last = said.trim().lines().last().unwrap_or("it said nothing");
        let how = if ran.status.code() == Some(124) { "took longer than 60 s" } else { "failed" };
        ensure!(ran.status.success(), "`{}`, which is to run before the server is held, {how}: {last}", self.before);
        say(json!({"event": "before", "seconds": began.elapsed().as_secs_f32()}));
        Ok(())
    }

    /// Has the copy catch up first when something is to run before the server is held. What that does is to be as fresh as
    /// it can be: a database goes on writing, and has more to go through again with every second.
    fn nearly(&mut self) -> Result<()> {
        if !self.before.is_empty() {
            // If the link breaks, the cut finds that out too, and tries again.
            self.copier.catch_up(self.freezer)?;
        }
        Ok(())
    }

    /// Whether there can be a cut now.
    fn ready(&mut self) -> Result<bool> {
        self.nearly()?;
        let ran = self.before().and_then(|()| self.freezer.is_as_it_was());
        if let Err(why) = &ran {
            say(json!({"event": "unable", "why": format!("{why:#}")}));
        }
        Ok(ran.is_ok())
    }

    /// Makes the last cut, and holds the server from then on.
    fn hold(&mut self, longest: Duration) -> Result<()> {
        self.copier.rules.longest_freeze = longest;
        let cut = self.copier.cut(self.freezer, true);
        self.copier.rules.longest_freeze = Rules::default().longest_freeze;
        self.report("landed", &cut?);
        Ok(())
    }

    /// Closes the server and has the database that follows take over. People were told of nothing after that.
    fn hand_over(&mut self, longest: Duration) -> Result<()> {
        self.freezer.close(longest).context(NotNow)?;
        let began = Instant::now();
        let end = self.following.as_mut().context(NotNow)?.hand_over().context(NotNow)?;
        say(json!({"event": "landed", "frozen_ms": began.elapsed().as_secs_f64() * 1e3, "end": end}));
        Ok(())
    }

    /// Lands with a fence in place, so that another can take the server's place. Answers whether to go on afterwards,
    /// which is not so once that is done. With `switch` there is no last cut, as the new server's database follows.
    fn leave(&mut self, longest: Duration, name: &str, switch: bool) -> Result<bool> {
        self.orders.lands.store(false, Ordering::Release);
        self.copier.patience(Patience::LANDING);
        let left = self.leave_now(longest, name, switch);
        self.copier.patience(Patience::COPYING);
        // Whatever came of it, the new server has taken over, or never will.
        self.following = None;
        match left {
            // The server serves, and the copy is as good as before. So another landing can be tried once the receiver is back.
            Err(why) if why.is::<NoWay>() || why.is::<TooMuch>() || why.is::<NotNow>() => {
                say(json!({"event": "thawed", "held": false, "why": format!("{why:#}")}));
                Ok(true)
            }
            left => left,
        }
    }

    fn leave_now(&mut self, longest: Duration, name: &str, switch: bool) -> Result<bool> {
        if !switch {
            self.nearly()?;
        }
        let ssh = std::env::var("SSH_CONNECTION").unwrap_or_default();
        // First, as it may take long, and a server that stops in the middle of it is not to be fenced when it starts.
        let wanted = self.orders.none().and_then(|()| self.before()).and_then(|()| self.freezer.is_as_it_was());
        let end = self.tunnel.as_ref();
        let far = end.map(way::far).transpose()?;
        let own = self.freezer.own.clone();
        let built = wanted.and_then(|()| {
            // Until all of it is there, also on the disk. So whoever asks how this ended finds nothing of it, or a landing
            // that can be called off.
            let _one = fence::only_one()?;
            let fence = Fence::build(&ssh, &self.receiver, far, Some(&own))?;
            // This goes through it too.
            let of = format!("{own} {name}").trim_end().to_owned();
            say(json!({"event": "fence", "of": of}));
            fence.prove()?;
            if let Some(end) = end {
                way::build(end, &ssh)
                    .context("this server cannot pass people on, and --no-way-on lands without that")?;
            }
            // Written before the server is held, so the copy has it too, where the fitter takes it away.
            fence::keep(&ssh, end, &of)?;
            // The user may have thought better of it, and then nobody has to wait at all.
            self.orders.none()?;
            if switch {
                self.following.as_mut().context("nothing follows this server any more")?.is_ready()?;
            }
            Ok(fence)
        });
        let ended = match built {
            Ok(fence) => {
                self.freezer.fence = Some(fence);
                let there = if switch { self.hand_over(longest) } else { self.hold(longest) };
                there.and_then(|()| self.leave_or_stay(switch))
            }
            Err(why) => {
                fence::settle_own(&own)?;
                say(json!({"event": "thawed", "held": false, "why": format!("{why:#}")}));
                return Ok(true);
            }
        };
        if matches!(ended, Ok(Left::Moved)) {
            self.freezer.thaw()?;
            // For the next start of the server, as the kernel forgets.
            fence::remember()?;
            say(json!({"event": "left"}));
            self.opened();
            say_pass_on(&ssh);
            return Ok(false);
        }
        // In this order, as what is written to a server that is held waits until it is not.
        let held = self.freezer.thaw();
        self.freezer.fence = None;
        fence::settle_own(&own)?;
        // Whether the server goes on matters more than why.
        let held = held?;
        let ended = ended?;
        say(json!({"event": "thawed", "held": held && !matches!(ended, Left::TooLate)}));
        Ok(!matches!(ended, Left::Stopped))
    }

    /// Waits until the new server can be reached. If nobody is there any more to say so, it is as good as it gets: who is
    /// passed on too early is so again, as they ask again.
    fn opened(&mut self) {
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(120) {
            match self.orders.next(Duration::from_secs(1)).as_deref() {
                Some("opened" | "stop") => return,
                Some(other) => say(json!({"event": "ignored", "order": other, "waiting_for": "opened"})),
                None => {}
            }
        }
    }

    /// Waits for word of how the landing went, for as long as the server is held.
    fn leave_or_stay(&mut self, switch: bool) -> Result<Left> {
        loop {
            match self.orders.next(Duration::from_millis(500)).as_deref() {
                // Somebody may have been told of something first, and only then it was written to a file.
                Some("commit") if switch => {
                    self.following.as_mut().context(NotNow)?.is_all().context(NotNow)?;
                    return Ok(if self.commit()? { Left::Moved } else { Left::TooLate });
                }
                Some("commit") => return Ok(if self.commit()? { Left::Moved } else { Left::TooLate }),
                Some("thaw") => return Ok(Left::Stays),
                Some("stop") => return Ok(Left::Stopped),
                Some(other) => say(json!({"event": "ignored", "order": other, "waiting_for": "commit"})),
                // The one who would tell may be gone without a word, and somebody else may have called it off.
                None if !self.freezer.held()? || self.freezer.fence.as_ref().is_some_and(Fence::called_off) => {
                    return Ok(Left::TooLate);
                }
                None => {}
            }
        }
    }

    /// Fences the server for good, if it was held until now. Nobody has heard of anything that it did since the last cut,
    /// as the fence went up before that.
    fn commit(&mut self) -> Result<bool> {
        let began = Instant::now();
        if !self.freezer.stand_down()? {
            return Ok(false);
        }
        let fence = self.freezer.fence.as_mut().context("there is no fence")?;
        if fence.decide(Decision::Committed)? != Decision::Committed {
            return Ok(false);
        }
        say(json!({"event": "fenced", "fence_ms": began.elapsed().as_secs_f64() * 1e3}));
        Ok(true)
    }

    /// Answers whether to go on afterwards.
    fn land(&mut self) -> Result<bool> {
        self.hold(self.hold)?;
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

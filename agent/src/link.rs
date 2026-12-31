//! The way to the receiver, over TCP.

use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde_json::json;
use socket2::{SockRef, TcpKeepalive};
use touchdown_wire::seal::{self, Key, Open, Seal};
use touchdown_wire::{self as wire, Hash, Kind, MoveId};

use crate::copier::{Dial, Link, NoWay, Patience};
use crate::say;

pub struct Tcp {
    stream: TcpStream,
    to: Seal<Wary>,
    from: Open<BufReader<TcpStream>>,
    asked: u64,
    /// For how long the receiver may say nothing.
    silence: Duration,
    /// How many bytes a second it may send, unless somebody waits for them.
    most: Option<u32>,
    /// Whether this link was given up.
    over: bool,
}

impl Tcp {
    /// Finds the receiver, and answers whether it still has this move's copy.
    fn connect(receiver: &Receiver, patience: Patience) -> io::Result<(Self, bool)> {
        let mut last = io::Error::new(io::ErrorKind::NotFound, "the address leads nowhere");
        for at in &receiver.addresses {
            match TcpStream::connect_timeout(at, Duration::from_secs(5)) {
                Ok(stream) => return Self::greet(stream, receiver, patience),
                Err(why) => last = why,
            }
        }
        Err(last)
    }

    fn greet(stream: TcpStream, receiver: &Receiver, patience: Patience) -> io::Result<(Self, bool)> {
        let silence = patience.silence;
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(Wary::LOOK))?;
        bear(&stream, silence)?;
        pace(&stream, receiver.most, patience)?;
        // Whoever has the address but not the key says nothing, or hangs up.
        stream.set_read_timeout(Some(silence / 2))?;
        let to = Wary { stream: stream.try_clone()?, silence };
        let (from, to) = seal::call(BufReader::new(stream.try_clone()?), to, &receiver.key)
            .map_err(|why| io::Error::new(why.kind(), format!("who answers there does not show the key: {why}")))?;
        stream.set_read_timeout(Some(silence))?;
        let mut link = Self { stream, to, from, asked: 0, silence, most: receiver.most, over: false };
        let mut hello = receiver.id.to_vec();
        hello.extend_from_slice(receiver.disk.as_bytes());
        wire::write(&mut link.to, Kind::Hello, receiver.size, wire::VERSION, &hello)?;
        let (still_there, _) = link.answer(Kind::Welcome)?;
        Ok((link, still_there == 1))
    }

    fn answer(&mut self, kind: Kind) -> io::Result<(u64, Vec<u8>)> {
        self.to.flush().map_err(|why| self.in_words(why))?;
        loop {
            let head = wire::read_head(&mut self.from).map_err(|why| self.in_words(why))?;
            let mut bytes = vec![0; head.bytes as usize];
            self.from.read_exact(&mut bytes).map_err(|why| self.in_words(why))?;
            return match head.kind {
                Kind::Here => continue,
                answered if answered == kind => Ok((head.a, bytes)),
                Kind::Failed => Err(wire::bad(String::from_utf8_lossy(&bytes))),
                other => Err(wire::bad(format!("{other:?} came where {kind:?} should have"))),
            };
        }
    }

    /// The system says "try again" when time runs out.
    fn in_words(&self, why: io::Error) -> io::Error {
        match why.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => io::Error::new(
                io::ErrorKind::TimedOut,
                format!("nothing was heard of the receiver for {} s", self.silence.as_secs()),
            ),
            _ => why,
        }
    }

    fn ask(&mut self, question: Kind, answer: Kind) -> io::Result<Vec<u8>> {
        self.asked += 1;
        self.send(question, self.asked, 0, &[])?;
        let (answered, bytes) = self.answer(answer)?;
        if answered != self.asked {
            return Err(wire::bad("an answer to another question"));
        }
        Ok(bytes)
    }

    fn send(&mut self, kind: Kind, a: u64, b: u64, bytes: &[u8]) -> io::Result<()> {
        if self.over {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "it was given up"));
        }
        wire::write(&mut self.to, kind, a, b, bytes).map_err(|broken| self.reason(broken))
    }

    /// When the receiver ends the link it says why first, which is worth more than that writing to it failed.
    fn reason(&mut self, broken: io::Error) -> io::Error {
        let _ = self.stream.set_read_timeout(Some(Duration::from_secs(1)));
        // It may still say every second that it is there.
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until
            && let Ok(head) = wire::read_head(&mut self.from)
        {
            let mut bytes = vec![0; head.bytes as usize];
            if self.from.read_exact(&mut bytes).is_err() {
                break;
            }
            if head.kind == Kind::Failed {
                return wire::bad(String::from_utf8_lossy(&bytes));
            }
        }
        self.in_words(broken)
    }
}

/// Writes to the receiver, which may take nothing for a while when its disk is slow. It still says every second that it is
/// there, and is given up only when it does not.
struct Wary {
    stream: TcpStream,
    silence: Duration,
}

impl Wary {
    /// How often to look whether it said something, while it takes nothing.
    const LOOK: Duration = Duration::from_millis(500);

    /// How much it said that was not read yet, which only gets more while this side writes.
    fn said(&self) -> libc::c_int {
        let mut bytes = 0;
        // SAFETY: this call writes one number, which lives across it.
        unsafe { libc::ioctl(self.stream.as_raw_fd(), libc::FIONREAD as _, &raw mut bytes) };
        bytes
    }
}

impl Write for Wary {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let (mut said, mut heard) = (self.said(), Instant::now());
        loop {
            match self.stream.write(bytes) {
                Err(why) if matches!(why.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    let now = self.said();
                    if now > said {
                        (said, heard) = (now, Instant::now());
                    } else if heard.elapsed() > self.silence {
                        return Err(why);
                    }
                }
                done => return done,
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The receiver says every second that it is there, also while it reads back a large disk for minutes. If its machine is
/// gone, the system may find that out before.
fn bear(stream: &TcpStream, silence: Duration) -> io::Result<()> {
    let socket = SockRef::from(stream);
    // Linux counts these in whole seconds, and refuses none at all.
    let pace = (silence / 4).max(Duration::from_secs(1));
    socket.set_tcp_keepalive(&TcpKeepalive::new().with_time(pace).with_interval(pace).with_retries(3))?;
    stream.set_read_timeout(Some(silence))
}

/// Has the system send no faster than the user allows, as people come to the server by the same line. A lost first packet
/// costs them a second.
fn pace(stream: &TcpStream, most: Option<u32>, patience: Patience) -> io::Result<()> {
    let Some(most) = most else { return Ok(()) };
    // The largest number is no limit at all.
    let most: libc::c_uint = if patience.hurry { libc::c_uint::MAX } else { most };
    // SAFETY: the option takes one number of this size, which lives across the call.
    let set = unsafe {
        let size = size_of_val(&most) as libc::socklen_t;
        libc::setsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_MAX_PACING_RATE, (&raw const most).cast(), size)
    };
    if set < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

impl Link for Tcp {
    fn data(&mut self, first: u64, bytes: &[u8]) -> io::Result<()> {
        self.send(Kind::Data, first, 0, bytes)
    }
    fn blank(&mut self, first: u64, count: u64) -> io::Result<()> {
        self.send(Kind::Blank, first, count, &[])
    }
    fn sync(&mut self) -> io::Result<()> {
        self.ask(Kind::Sync, Kind::Synced).map(drop)
    }
    fn cut(&mut self) -> io::Result<Hash> {
        self.ask(Kind::Cut, Kind::CutDone)?.try_into().map_err(|_| wire::bad("a hash of the wrong length"))
    }
    fn patience(&mut self, patience: Patience) {
        // If this fails the link is broken already, which its next use finds out.
        let _ = bear(&self.stream, patience.silence).and_then(|()| pace(&self.stream, self.most, patience));
        self.silence = patience.silence;
        self.to.get_mut().silence = patience.silence;
    }
    fn end(&mut self) {
        self.over = true;
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// Finds the receiver again whenever the link breaks.
pub struct Receiver {
    pub addresses: Vec<SocketAddr>,
    pub key: Key,
    pub id: MoveId,
    /// The disk's name on the receiver's machine.
    pub disk: String,
    pub size: u64,
    /// How many bytes a second to send at the most while the server serves.
    pub most: Option<u32>,
    /// Whether it was ever found.
    pub met: bool,
    /// Since when it is not there, if somebody was told so. They are also told when it is back.
    pub lost: Option<Instant>,
    /// Whether the agent was told to stop, and need not go on trying.
    pub stop: Arc<AtomicBool>,
    /// Whether a landing waits for this, which is not to wait as long as a copy may.
    pub lands: Arc<AtomicBool>,
}

impl Dial for Receiver {
    type Link = Tcp;
    fn dial(&mut self, patience: Patience) -> Result<(Tcp, bool)> {
        let began = Instant::now();
        let mut wait = Duration::from_millis(100);
        loop {
            match Tcp::connect(self, patience) {
                Ok(linked) => {
                    self.met = true;
                    if let Some(since) = self.lost.take() {
                        say(json!({"event": "link_back", "seconds": since.elapsed().as_secs_f32()}));
                    }
                    return Ok(linked);
                }
                Err(why) if why.kind() == io::ErrorKind::InvalidData => {
                    return Err(why).context("the receiver");
                }
                Err(why)
                    if began.elapsed() > patience.dial
                        || self.lands.load(Ordering::Acquire) && began.elapsed() > Patience::LANDING.dial
                        || self.stop.load(Ordering::Acquire) =>
                {
                    return Err(why).with_context(|| format!("at {:?}", self.addresses)).context(NoWay);
                }
                Err(why) => {
                    if self.met && self.lost.is_none() {
                        say(json!({"event": "link_lost", "why": why.to_string(), "seconds": patience.dial.as_secs()}));
                        self.lost = Some(began);
                    }
                    thread::sleep(wait);
                }
            }
            wait = (wait * 2).min(Duration::from_secs(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::net::TcpListener;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU8, AtomicUsize};

    use touchdown_wire::CHUNK;

    use super::*;
    use crate::chunks::Chunks;
    use crate::copier::{Copier, Disk, Freezer, Marks, Rules};

    /// A disk in memory, and which of its chunks were written to.
    #[derive(Clone)]
    struct Memory(Rc<RefCell<(Vec<u8>, Chunks)>>, Vec<u8>);

    impl Disk for Memory {
        fn size(&self) -> u64 {
            self.0.borrow().0.len() as u64
        }
        fn read(&mut self, first: u64, count: u64) -> io::Result<&[u8]> {
            let at = first as usize * CHUNK;
            let length = wire::length(self.size(), first, count) as usize;
            self.1 = self.0.borrow().0[at..at + length].to_vec();
            Ok(&self.1)
        }
    }

    impl Marks for Memory {
        fn take(&mut self, into: &mut Chunks) -> Result<()> {
            into.add_all(&self.0.borrow_mut().1.take());
            Ok(())
        }
    }

    impl Freezer for Memory {
        fn settle(&mut self) -> Result<()> {
            Ok(())
        }
        fn spare_memory(&self) -> Result<u64> {
            Ok(u64::MAX)
        }
        fn freeze(&mut self, _: Duration) -> Result<()> {
            Ok(())
        }
        fn held(&mut self) -> Result<bool> {
            Ok(true)
        }
        fn thaw(&mut self) -> Result<bool> {
            Ok(true)
        }
    }

    #[test]
    fn a_disk_arrives_over_links_that_break() {
        // Neither whole chunks nor all of it full.
        let size = 700 * CHUNK + 5 * 512;
        let mut disk: Vec<u8> = (0..size).map(|at| (at / 512 * 7 + at) as u8).collect();
        disk[100 * CHUNK..400 * CHUNK].fill(0);
        let file = std::env::temp_dir().join(format!("touchdown-link-{}", std::process::id()));
        // As Virtax gives it: larger, and with something on it.
        std::fs::write(&file, vec![7; size + 9 * 512]).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addresses = vec![listener.local_addr().unwrap()];
        thread::spawn(move || {
            let mut copy = None;
            for (number, link) in listener.incoming().flatten().enumerate() {
                if number < 4 {
                    let link = link.try_clone().unwrap();
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(5 + 10 * number as u64));
                        let _ = link.shutdown(Shutdown::Both);
                    });
                }
                let Ok(link) = touchdown_receiver::Link::answer(link, &[5; 32]) else {
                    continue;
                };
                let _ = touchdown_receiver::serve(link, &mut copy);
            }
        });
        let receiver = Receiver {
            addresses,
            key: [5; 32],
            id: *b"one move of many",
            disk: file.display().to_string(),
            size: size as u64,
            most: None,
            met: false,
            lost: None,
            stop: Arc::default(),
            lands: Arc::default(),
        };
        let chunks = wire::chunks(size as u64);
        let mut memory = Memory(Rc::new(RefCell::new((disk, Chunks::none(chunks)))), Vec::new());
        let rules = Rules { sync_every: 1 << 20, ..Rules::default() };
        let mut copier = Copier::new(memory.clone(), memory.clone(), receiver, rules).unwrap();
        copier.round(&mut |_, _| Ok(())).unwrap();
        for step in 1..20_usize {
            let at = step * 35 * CHUNK + step * 512;
            {
                let (disk, marks) = &mut *memory.0.borrow_mut();
                disk[at..at + 3 * CHUNK].fill([0, step as u8][step % 2]);
                marks.add_run((at / CHUNK) as u64, 4);
            }
            copier.cut(&mut memory.clone(), step == 19).unwrap();
            let there = std::fs::read(&file).unwrap();
            assert!(there[..size] == memory.0.borrow().0, "the copy differs after cut {step}");
        }
        memory.1.clear();
        std::fs::remove_file(&file).unwrap();
    }

    /// What is between the agent and the receiver.
    struct Between {
        at: SocketAddr,
        does: Arc<AtomicU8>,
        links: Arc<AtomicUsize>,
    }

    /// Passes everything on.
    const PASS: u8 = 0;
    /// Takes everything without a word, as a proxy does for a machine that is not there any more.
    const LOSE: u8 = 1;
    /// Keeps everything, and passes it on later.
    const KEEP: u8 = 2;
    /// Keeps what is for the receiver, as if that were slow, and passes on what it says.
    const SLOW: u8 = 3;

    fn between(to: SocketAddr) -> Between {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let there = Between { at: listener.local_addr().unwrap(), does: Arc::default(), links: Arc::default() };
        let (does, links) = (Arc::clone(&there.does), Arc::clone(&there.links));
        thread::spawn(move || {
            for here in listener.incoming().flatten() {
                links.fetch_add(1, Ordering::Relaxed);
                let there = TcpStream::connect(to).unwrap();
                let ways = [
                    (here.try_clone().unwrap(), there.try_clone().unwrap(), [KEEP, SLOW]),
                    (there, here, [KEEP, KEEP]),
                ];
                for (mut from, mut to, waits) in ways {
                    let does = Arc::clone(&does);
                    thread::spawn(move || {
                        let mut bytes = vec![0; 64 << 10];
                        while let Ok(some @ 1..) = from.read(&mut bytes) {
                            while waits.contains(&does.load(Ordering::Relaxed)) {
                                thread::sleep(Duration::from_millis(10));
                            }
                            if does.load(Ordering::Relaxed) != LOSE && to.write_all(&bytes[..some]).is_err() {
                                break;
                            }
                        }
                        let _ = to.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        there
    }

    /// Copies a disk of so many chunks to a receiver behind something, and then does to that what `then` says.
    fn over(
        chunks: usize,
        name: &str,
        most: Option<u32>,
        then: impl FnOnce(&Between, &mut Copier<Memory, Memory, Receiver>, &Memory),
    ) {
        let size = chunks * CHUNK;
        let file = std::env::temp_dir().join(format!("touchdown-{name}-{}", std::process::id()));
        std::fs::write(&file, vec![0; size]).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let there = listener.local_addr().unwrap();
        thread::spawn(move || {
            let mut copy = None;
            for link in listener.incoming().flatten() {
                if let Ok(link) = touchdown_receiver::Link::answer(link, &[5; 32]) {
                    let _ = touchdown_receiver::serve(link, &mut copy);
                }
            }
        });
        let between = between(there);
        let receiver = Receiver {
            addresses: vec![between.at],
            key: [5; 32],
            id: *b"one move of many",
            disk: file.display().to_string(),
            size: size as u64,
            most,
            met: false,
            lost: None,
            stop: Arc::default(),
            lands: Arc::default(),
        };
        let memory =
            Memory(Rc::new(RefCell::new((vec![7; size], Chunks::none(wire::chunks(size as u64))))), Vec::new());
        let mut copier = Copier::new(memory.clone(), memory.clone(), receiver, Rules::default()).unwrap();
        copier.cut(&mut memory.clone(), false).unwrap();
        copier.patience(Patience { silence: Duration::from_millis(2500), dial: Duration::from_secs(1), hurry: false });

        then(&between, &mut copier, &memory);
        between.does.store(PASS, Ordering::Relaxed);
        copier.cut(&mut memory.clone(), true).unwrap();
        assert!(std::fs::read(&file).unwrap() == memory.0.borrow().0, "the copy is not the disk in the end");
        std::fs::remove_file(&file).unwrap();
    }

    fn write(memory: &Memory, chunks: usize) {
        let (disk, marks) = &mut *memory.0.borrow_mut();
        disk[..chunks * CHUNK].fill(8);
        marks.add_run(0, chunks as u64);
    }

    #[test]
    fn it_takes_no_more_of_the_line_than_it_may_unless_somebody_waits() {
        const MIB: u32 = 1 << 20;
        over(400, "limit", Some(10 * MIB), |_, copier, memory| {
            let mut takes = |hurry| {
                copier.patience(Patience { hurry, ..Patience::COPYING });
                write(memory, 400);
                // What is there already is not sent again.
                memory.0.borrow_mut().0.fill(20 + u8::from(hurry));
                let began = Instant::now();
                copier.round(&mut |_, _| Ok(())).unwrap();
                began.elapsed()
            };
            // 25 MiB, of which some go at once.
            let (limited, hurried) = (takes(false), takes(true));
            assert!(limited > Duration::from_millis(1500), "it took {limited:?} with a limit");
            assert!(hurried < limited / 2, "it took {hurried:?} when somebody waited, and {limited:?} else");
        });
    }

    #[test]
    fn a_receiver_that_is_gone_is_given_up_though_something_still_answers_for_it() {
        // Whether what was sent is lost, or comes much later with its answers.
        for (does, name) in [(LOSE, "lost"), (KEEP, "late")] {
            over(40, name, None, |between, copier, memory| {
                write(memory, 1);
                between.does.store(does, Ordering::Relaxed);
                let began = Instant::now();
                let why = copier.cut(&mut memory.clone(), true).unwrap_err();
                assert!(why.is::<NoWay>(), "{why:#}");
                assert!(began.elapsed() < Duration::from_secs(9), "it took {:?}", began.elapsed());
            });
        }
    }

    #[test]
    fn a_receiver_that_is_slow_and_says_that_it_is_there_is_waited_for() {
        // More than what is on its way can hold.
        over(1024, "slow", None, |between, copier, memory| {
            write(memory, 1024);
            between.does.store(SLOW, Ordering::Relaxed);
            let does = Arc::clone(&between.does);
            let later = thread::spawn(move || {
                thread::sleep(Duration::from_secs(5));
                does.store(PASS, Ordering::Relaxed);
            });
            let began = Instant::now();
            copier.cut(&mut memory.clone(), true).unwrap();
            assert!(began.elapsed() > Duration::from_secs(4), "it was not slow: {:?}", began.elapsed());
            assert_eq!(between.links.load(Ordering::Relaxed), 1, "a link that worked was given up");
            later.join().unwrap();
        });
    }
}

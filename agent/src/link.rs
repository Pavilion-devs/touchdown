//! The way to the receiver, over TCP.

use std::io::{self, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use socket2::{SockRef, TcpKeepalive};
use touchdown_wire::seal::{self, Key, Open, Seal};
use touchdown_wire::{self as wire, Hash, Kind, MoveId};

use crate::copier::{Dial, Link};

/// A link on which nothing is heard for this long is taken as broken.
const SILENCE: Duration = Duration::from_secs(20);

pub struct Tcp {
    stream: TcpStream,
    to: Seal<TcpStream>,
    from: Open<BufReader<TcpStream>>,
    asked: u64,
}

impl Tcp {
    /// Finds the receiver, and answers whether it still has this move's copy.
    fn connect(receiver: &Receiver) -> io::Result<(Self, bool)> {
        let mut last = io::Error::new(io::ErrorKind::NotFound, "the address leads nowhere");
        for at in &receiver.addresses {
            match TcpStream::connect_timeout(at, Duration::from_secs(5)) {
                Ok(stream) => return Self::greet(stream, receiver),
                Err(why) => last = why,
            }
        }
        Err(last)
    }

    fn greet(stream: TcpStream, receiver: &Receiver) -> io::Result<(Self, bool)> {
        stream.set_nodelay(true)?;
        let socket = SockRef::from(&stream);
        // The receiver may be reading back a large disk and say nothing for minutes, so silence is judged by whether
        // its machine still answers, and not by whether it does.
        socket.set_tcp_keepalive(
            &TcpKeepalive::new()
                .with_time(SILENCE / 4)
                .with_interval(SILENCE / 4)
                .with_retries(3),
        )?;
        #[cfg(target_os = "linux")]
        socket.set_tcp_user_timeout(Some(SILENCE))?;
        // Whoever has the address but not the key says nothing, or hangs up.
        stream.set_read_timeout(Some(SILENCE / 2))?;
        let (from, to) = seal::call(BufReader::new(stream.try_clone()?), stream.try_clone()?, &receiver.key)
            .map_err(|why| io::Error::new(why.kind(), format!("who answers there does not show the key: {why}")))?;
        stream.set_read_timeout(None)?;
        let mut link = Self { stream, to, from, asked: 0 };
        let mut hello = receiver.id.to_vec();
        hello.extend_from_slice(receiver.disk.as_bytes());
        wire::write(&mut link.to, Kind::Hello, receiver.size, wire::VERSION, &hello)?;
        let (still_there, _) = link.answer(Kind::Welcome)?;
        Ok((link, still_there == 1))
    }

    fn answer(&mut self, kind: Kind) -> io::Result<(u64, Vec<u8>)> {
        self.to.flush()?;
        let head = wire::read_head(&mut self.from)?;
        let mut bytes = vec![0; head.bytes as usize];
        self.from.read_exact(&mut bytes)?;
        match head.kind {
            answered if answered == kind => Ok((head.a, bytes)),
            Kind::Failed => Err(wire::bad(String::from_utf8_lossy(&bytes))),
            other => Err(wire::bad(format!("{other:?} came where {kind:?} should have"))),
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
        wire::write(&mut self.to, kind, a, b, bytes).map_err(|broken| self.reason(broken))
    }

    /// When the receiver ends the link it says why first, which is worth more than that writing to it failed.
    fn reason(&mut self, broken: io::Error) -> io::Error {
        let _ = self.stream.set_read_timeout(Some(Duration::from_secs(1)));
        while let Ok(head) = wire::read_head(&mut self.from) {
            let mut bytes = vec![0; head.bytes as usize];
            if self.from.read_exact(&mut bytes).is_err() {
                break;
            }
            if head.kind == Kind::Failed {
                return wire::bad(String::from_utf8_lossy(&bytes));
            }
        }
        broken
    }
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
        self.ask(Kind::Cut, Kind::CutDone)?
            .try_into()
            .map_err(|_| wire::bad("a hash of the wrong length"))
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
    /// How long to go on trying.
    pub patience: Duration,
}

impl Dial for Receiver {
    type Link = Tcp;
    fn dial(&mut self) -> Result<(Tcp, bool)> {
        let began = Instant::now();
        let mut wait = Duration::from_millis(100);
        loop {
            match Tcp::connect(self) {
                Ok(linked) => return Ok(linked),
                Err(why) if why.kind() == io::ErrorKind::InvalidData => {
                    return Err(why).context("the receiver");
                }
                Err(why) if began.elapsed() > self.patience => {
                    return Err(why).with_context(|| format!("no way to the receiver at {:?}", self.addresses));
                }
                Err(_) => thread::sleep(wait),
            }
            wait = (wait * 2).min(Duration::from_secs(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::net::{Shutdown, TcpListener};
    use std::rc::Rc;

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
            patience: Duration::from_secs(10),
        };
        let chunks = wire::chunks(size as u64);
        let mut memory = Memory(Rc::new(RefCell::new((disk, Chunks::none(chunks)))), Vec::new());
        let rules = Rules {
            sync_every: 1 << 20,
            ..Rules::default()
        };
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
}

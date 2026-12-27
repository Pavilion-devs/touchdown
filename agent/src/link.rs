//! The way to the receiver, over TCP.

use std::io::{self, BufReader, BufWriter, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use socket2::{SockRef, TcpKeepalive};
use touchdown_wire::{self as wire, Hash, Kind, MoveId};

use crate::copier::{Dial, Link};

/// A link on which nothing is heard for this long is taken as broken.
const SILENCE: Duration = Duration::from_secs(20);

pub struct Tcp {
    to: BufWriter<TcpStream>,
    from: BufReader<TcpStream>,
    asked: u64,
}

impl Tcp {
    fn connect(address: &str, id: &MoveId, disk: &str, size: u64) -> io::Result<(Self, bool)> {
        let mut last = io::Error::new(io::ErrorKind::NotFound, "the address leads nowhere");
        for at in address.to_socket_addrs()? {
            match TcpStream::connect_timeout(&at, Duration::from_secs(5)) {
                Ok(stream) => return Self::greet(stream, id, disk, size),
                Err(why) => last = why,
            }
        }
        Err(last)
    }

    fn greet(stream: TcpStream, id: &MoveId, disk: &str, size: u64) -> io::Result<(Self, bool)> {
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
        let mut link = Self {
            from: BufReader::new(stream.try_clone()?),
            to: BufWriter::with_capacity(256 << 10, stream),
            asked: 0,
        };
        let mut hello = id.to_vec();
        hello.extend_from_slice(disk.as_bytes());
        wire::write(&mut link.to, Kind::Hello, size, wire::VERSION, &hello)?;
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
        let _ = self.from.get_ref().set_read_timeout(Some(Duration::from_secs(1)));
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
    pub address: String,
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
            match Tcp::connect(&self.address, &self.id, &self.disk, self.size) {
                Ok(linked) => return Ok(linked),
                Err(why) if why.kind() == io::ErrorKind::InvalidData => {
                    return Err(why).context("the receiver");
                }
                Err(why) if began.elapsed() > self.patience => {
                    return Err(why).with_context(|| format!("no way to the receiver at {}", self.address));
                }
                Err(_) => thread::sleep(wait),
            }
            wait = (wait * 2).min(Duration::from_secs(2));
        }
    }
}

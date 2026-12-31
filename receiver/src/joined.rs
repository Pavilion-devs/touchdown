//! Joins the agent on the old server with the new server, neither of which can call the other, so that the new database gets
//! the old one's log. What the two say goes along as it is, and only the agent's part of the way leaves Virtax.

use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use touchdown_wire::seal::{Open, Seal};

use crate::Hurried;

#[derive(Default)]
pub struct Exchange {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// The new server that called last, if no agent has come for it yet.
    server: Option<TcpStream>,
    /// How many agents have come for one.
    agents: u64,
    /// The two that are joined.
    joined: Vec<TcpStream>,
}

impl State {
    /// Whoever calls again has given up on its last call, also if the other one does not know that yet.
    fn part(&mut self) {
        for one in self.joined.drain(..) {
            let _ = one.shutdown(Shutdown::Both);
        }
    }
}

impl Exchange {
    /// Lets those in who say the word, for as long as this program runs.
    pub fn listen(&self, listener: &TcpListener, word: &str) {
        thread::scope(|scope| {
            for stream in listener.incoming().flatten() {
                scope.spawn(move || {
                    if says(&stream, word).is_ok_and(|says| says) {
                        eprintln!("the new server is here");
                        let mut state = self.state.lock().unwrap();
                        state.part();
                        state.server = Some(stream);
                        self.changed.notify_all();
                    }
                });
            }
        });
    }

    /// Joins an agent with the new server that called, or calls next, until one of them hangs up, or calls again.
    pub fn join(&self, from: Open<BufReader<Hurried>>, to: Seal<TcpStream>) -> io::Result<()> {
        const LONGEST: Duration = Duration::from_secs(300);
        let agent = to.get_ref().try_clone()?;
        let hang_up = |agent: &TcpStream, why: &str| {
            let _ = agent.shutdown(Shutdown::Both);
            Err(io::Error::other(why.to_owned()))
        };
        let mut state = self.state.lock().unwrap();
        state.part();
        state.agents += 1;
        let (own, began) = (state.agents, Instant::now());
        self.changed.notify_all();
        let server = loop {
            if state.agents != own {
                return hang_up(&agent, "the agent called again");
            }
            if let Some(server) = state.server.take() {
                break server;
            }
            if began.elapsed() > LONGEST {
                return hang_up(&agent, "no new server came");
            }
            state = self.changed.wait_timeout(state, Duration::from_secs(5)).unwrap().0;
        };
        state.joined = vec![agent, server.try_clone()?];
        drop(state);
        joined(from, to, &server)
    }
}

/// Whether who called says the word, for which there is not much time.
fn says(stream: &TcpStream, word: &str) -> io::Result<bool> {
    let mut said = vec![0; word.len()];
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    (&*stream).read_exact(&mut said)?;
    stream.set_read_timeout(None)?;
    stream.set_nodelay(true)?;
    // All of it, however early they differ.
    Ok(said.iter().zip(word.as_bytes()).fold(0, |differ, (a, b)| differ | (a ^ b)) == 0)
}

fn joined(mut from: Open<BufReader<Hurried>>, mut to: Seal<TcpStream>, server: &TcpStream) -> io::Result<()> {
    let agent = to.get_ref().try_clone()?;
    let end = || {
        let _ = agent.shutdown(Shutdown::Both);
        let _ = server.shutdown(Shutdown::Both);
    };
    thread::scope(|scope| {
        let there = scope.spawn(|| {
            let ended = pass(&mut from, &mut &*server);
            end();
            ended
        });
        let back = pass(&mut &*server, &mut to);
        end();
        there.join().unwrap_or(Ok(())).and(back)
    })
}

/// Passes on what comes as soon as it comes.
fn pass(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut bytes = vec![0; 256 << 10];
    loop {
        match from.read(&mut bytes)? {
            0 => return Ok(()),
            some => to.write_all(&bytes[..some]).and_then(|()| to.flush())?,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use touchdown_wire::{follow, seal};

    use super::*;
    use crate::Caller;

    const KEY: seal::Key = [5; 32];

    /// An exchange that lets agents in at the first address and new servers at the second.
    fn exchange() -> (std::net::SocketAddr, std::net::SocketAddr) {
        let (outside, inside) = (TcpListener::bind("127.0.0.1:0").unwrap(), TcpListener::bind("127.0.0.1:0").unwrap());
        let at = (outside.local_addr().unwrap(), inside.local_addr().unwrap());
        let exchange = Arc::new(Exchange::default());
        let other = exchange.clone();
        thread::spawn(move || other.listen(&inside, &follow::word(&KEY)));
        thread::spawn(move || {
            for stream in outside.incoming().flatten() {
                let exchange = exchange.clone();
                thread::spawn(move || match Caller::answer(stream, &KEY, true) {
                    Ok(Caller::Database(from, to)) => exchange.join(from, to),
                    _ => Ok(()),
                });
            }
        });
        at
    }

    fn agent(at: std::net::SocketAddr) -> (Open<TcpStream>, Seal<TcpStream>) {
        let stream = TcpStream::connect(at).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(9))).unwrap();
        seal::call(stream.try_clone().unwrap(), stream, &follow::key(&KEY)).unwrap()
    }

    fn server(at: std::net::SocketAddr, word: &str) -> TcpStream {
        let mut stream = TcpStream::connect(at).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(9))).unwrap();
        stream.write_all(word.as_bytes()).unwrap();
        stream
    }

    #[test]
    fn the_two_are_joined_whoever_comes_first_and_again_after_a_break() {
        let (outside, inside) = exchange();
        for server_first in [true, false] {
            let early = server_first.then(|| server(inside, &follow::word(&KEY)));
            let (mut from, mut to) = agent(outside);
            let mut there = early.unwrap_or_else(|| server(inside, &follow::word(&KEY)));
            let (mut a, mut b) = ([0; 4], [0; 5]);
            to.write_all(b"down").and_then(|()| to.flush()).unwrap();
            there.read_exact(&mut a).unwrap();
            there.write_all(b"touch").unwrap();
            from.read_exact(&mut b).unwrap();
            assert_eq!((&a, &b), (b"down", b"touch"));
            // Either may end it, and the other hears of that.
            if server_first {
                drop((from, to));
                assert_eq!(there.read(&mut a).unwrap_or(0), 0);
            } else {
                drop(there);
                assert_eq!(from.read(&mut b).unwrap_or(0), 0);
            }
        }
    }

    #[test]
    fn a_stranger_inside_gets_nothing_and_an_agent_that_calls_again_does() {
        let (outside, inside) = exchange();
        let mut stranger = server(inside, &follow::word(&[6; 32]));
        let (mut first, _to) = agent(outside);
        assert_eq!(stranger.read(&mut [0]).unwrap_or(0), 0, "it was let in");
        let (mut from, _to_2) = agent(outside);
        assert_eq!(first.read(&mut [0]).unwrap_or(0), 0, "the first call goes on");
        let mut there = server(inside, &follow::word(&KEY));
        there.write_all(b"x").unwrap();
        from.read_exact(&mut [0]).unwrap();
        // The new server was lost without a word, and another one calls. So the agent hears that it has to call again.
        let mut other = server(inside, &follow::word(&KEY));
        assert_eq!(from.read(&mut [0]).unwrap_or(0), 0, "it goes on with one that is gone");
        assert_eq!(there.read(&mut [0]).unwrap_or(0), 0);
        let (mut from, _to_3) = agent(outside);
        other.write_all(b"y").unwrap();
        from.read_exact(&mut [0]).unwrap();
    }
}

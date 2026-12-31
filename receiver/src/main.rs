//! `touchdown-receiver [ADDRESS:PORT [ADDRESS:PORT]]` runs in a machine on Virtax. Its input is the key of the move, as a line.
//! At the second address the new server may call, whose database is to follow the old one's.

use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::{io, thread};

use anyhow::{Context, Result};
use touchdown_receiver::joined::Exchange;
use touchdown_receiver::{Caller, Link};
use touchdown_wire::follow;
use touchdown_wire::seal::{self, Key};

/// The port may be open to the world, so not everyone who comes is asked in at once.
const MOST_AT_THE_DOOR: usize = 256;

fn main() -> Result<()> {
    let address = std::env::args().nth(1).unwrap_or_else(|| "0.0.0.0:9000".into());
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let key = seal::key(&line).context("the input")?;
    let listener = TcpListener::bind(&address).with_context(|| address.clone())?;
    eprintln!("listening on {}", listener.local_addr()?);
    let (links, next) = mpsc::channel::<(String, Link)>();
    let exchange = match std::env::args().nth(2) {
        Some(inside) => {
            let inside = TcpListener::bind(&inside).context(inside)?;
            let exchange: &'static Exchange = Box::leak(Box::default());
            thread::spawn(move || exchange.listen(&inside, &follow::word(&key)));
            Some(exchange)
        }
        None => None,
    };
    thread::spawn(move || let_in(&listener, &key, &links, exchange));
    let mut copy = None;
    for (who, link) in next {
        eprintln!("{who} is here");
        match touchdown_receiver::serve(link, &mut copy) {
            Ok(()) => eprintln!("{who} is done"),
            Err(why) => eprintln!("{who} is gone: {why:#}"),
        }
    }
    Ok(())
}

/// Passes on who holds the key, and joins those with the new server who come for that.
fn let_in(listener: &TcpListener, key: &Key, links: &mpsc::Sender<(String, Link)>, exchange: Option<&Exchange>) {
    let at_the_door = AtomicUsize::new(0);
    let last: Mutex<Option<TcpStream>> = Mutex::new(None);
    thread::scope(|scope| {
        for stream in listener.incoming().flatten() {
            if at_the_door.fetch_add(1, Ordering::Relaxed) >= MOST_AT_THE_DOOR {
                at_the_door.fetch_sub(1, Ordering::Relaxed);
                continue;
            }
            let (at_the_door, last) = (&at_the_door, &last);
            scope.spawn(move || {
                let who = stream.peer_addr().map_or_else(|_| "someone".into(), |who| who.to_string());
                let caller = Caller::answer(stream, key, exchange.is_some());
                at_the_door.fetch_sub(1, Ordering::Relaxed);
                let link = match (caller, exchange) {
                    (Ok(Caller::Database(from, to)), Some(exchange)) => {
                        eprintln!("{who} is here for the new server");
                        let ended = exchange.join(from, to);
                        return eprintln!("{who} and the new server are done: {ended:?}");
                    }
                    (Ok(Caller::Database(..)), None) => Err(io::ErrorKind::PermissionDenied.into()),
                    (Ok(Caller::Disk(link)), _) => link.stream().map(|stream| (stream, link)),
                    (Err(why), _) => Err(why),
                };
                match link {
                    Ok((stream, link)) => {
                        // The agent has one link at a time. A new one means that it gave up on the last, which may look
                        // alive here. A stranger does not get this far, so none can end the agent's link.
                        let mut last = last.lock().unwrap();
                        if let Some(last) = last.replace(stream) {
                            let _ = last.shutdown(Shutdown::Both);
                        }
                        let _ = links.send((who, link));
                    }
                    Err(why) => eprintln!("{who} was not let in: {why}"),
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::time::Duration;

    use touchdown_wire::{self as wire, Kind};

    use super::*;

    #[test]
    fn strangers_do_not_end_the_agents_link_and_the_agent_does() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap();
        let (links, next) = mpsc::channel();
        thread::spawn(move || let_in(&listener, &[1; 32], &links, None));
        let call = |key| {
            let stream = TcpStream::connect(at).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(9))).unwrap();
            seal::call(stream.try_clone().unwrap(), stream, &key)
        };
        let (mut from, _to) = call([1; 32]).unwrap();
        let (_, first) = next.recv().unwrap();

        assert!(call([2; 32]).is_err(), "a wrong key was let in");
        let mut rude = TcpStream::connect(at).unwrap();
        rude.write_all(&[0xff; 4096]).unwrap();
        let mut slow = TcpStream::connect(at).unwrap();
        slow.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        assert!(next.recv_timeout(Duration::from_millis(500)).is_err(), "a stranger was let in");
        assert_eq!(wire::read_head(&mut from).unwrap().kind, Kind::Here, "the link ended");

        // However it drips, it has to leave after five seconds.
        for _ in 0..12 {
            let _ = slow.write_all(&[0]);
            thread::sleep(Duration::from_millis(500));
        }
        let gone = slow.read(&mut [0]);
        let waits = |why: &io::Error| matches!(why.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut);
        assert!(!gone.as_ref().is_err_and(waits), "a slow stranger still waits");

        let _second = call([1; 32]).unwrap();
        next.recv().unwrap();
        // What it said before that is still on its way.
        let said = std::iter::from_fn(|| wire::read_head(&mut from).ok()).take(100).count();
        assert!(said < 100, "the old link goes on");
        drop(first);
    }
}

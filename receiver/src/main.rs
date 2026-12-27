//! `touchdown-receiver [ADDRESS:PORT]` runs in a machine on Virtax.

use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;

use anyhow::{Context, Result};

fn main() -> Result<()> {
    let address = std::env::args().nth(1).unwrap_or_else(|| "0.0.0.0:9000".into());
    let listener = TcpListener::bind(&address).with_context(|| address.clone())?;
    eprintln!("listening on {}", listener.local_addr()?);
    let (links, next) = mpsc::channel::<TcpStream>();
    thread::spawn(move || {
        let mut last: Option<TcpStream> = None;
        for link in listener.incoming().flatten() {
            // The agent has one link at a time. A new one means that it gave up on the last, which may look alive here.
            if let Some(last) = last.replace(match link.try_clone() {
                Ok(link) => link,
                Err(_) => continue,
            }) {
                let _ = last.shutdown(Shutdown::Both);
            }
            if links.send(link).is_err() {
                return;
            }
        }
    });
    let mut copy = None;
    for link in next {
        let who = link.peer_addr().map_or_else(|_| "someone".into(), |who| who.to_string());
        eprintln!("{who} is here");
        let _ = link.set_nodelay(true);
        match touchdown_receiver::serve(&link, &mut copy) {
            Ok(()) => eprintln!("{who} is done"),
            Err(why) => eprintln!("{who} is gone: {why:#}"),
        }
        let _ = link.shutdown(Shutdown::Both);
    }
    Ok(())
}

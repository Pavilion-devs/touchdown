//! How the new server's database follows the old one's: what the agent on the old server and the follower on the new one
//! say to each other.
//!
//! The new PostgreSQL speaks to the old one as any that follows another, and what the two say goes along here as it is.
//! Neither side can call the other. So both call the receiver, the agent by the public port and with a key of its own,
//! the new server from the inside with a word that only this move has, and the receiver joins the two.

use std::io::{self, Read, Write};
use std::net::SocketAddr;

use serde::{Deserialize, Serialize};

use crate::seal::Key;

/// Where the receiver waits for the new server. No public port leads there.
pub const PORT: u16 = 9001;
/// The most bytes that one message carries.
const MOST: usize = 1 << 20;

/// The key of the agent's second link, by which the receiver tells it from the first.
pub fn key(of: &Key) -> Key {
    blake3::derive_key("touchdown 2026-12-31 the database's log", of)
}

/// What the new server says first, so that no other machine is taken for it.
pub fn word(of: &Key) -> String {
    let word = blake3::derive_key("touchdown 2026-12-31 the new server's word", of);
    word.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Where the new server finds the receiver, and the word that it says there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub at: SocketAddr,
    pub word: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// The new PostgreSQL calls the old one, and this call has this number. The one before it is over, but some of that may
    /// still be on its way.
    Call(u32),
    /// What one of the two said to the other in this call.
    Bytes(u32, Vec<u8>),
    /// One of them hung up.
    End(u32),
    /// A line of JSON, from the agent to the follower or back.
    Word(Vec<u8>),
}

pub fn write(to: &mut impl Write, message: &Message) -> io::Result<()> {
    let (kind, call, bytes): (u8, u32, &[u8]) = match message {
        Message::Call(call) => (1, *call, &[]),
        Message::Bytes(call, bytes) => (2, *call, bytes),
        Message::End(call) => (3, *call, &[]),
        Message::Word(bytes) => (4, 0, bytes),
    };
    let mut head = [kind, 0, 0, 0, 0, 0, 0, 0, 0];
    head[1..5].copy_from_slice(&call.to_le_bytes());
    head[5..].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
    to.write_all(&head)?;
    to.write_all(bytes)?;
    to.flush()
}

pub fn read(from: &mut impl Read) -> io::Result<Message> {
    let mut head = [0; 9];
    from.read_exact(&mut head)?;
    let number = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap());
    let (call, length) = (number(1), number(5) as usize);
    if length > MOST {
        return Err(crate::bad("a message longer than any may be"));
    }
    let mut bytes = vec![0; length];
    from.read_exact(&mut bytes)?;
    Ok(match head[0] {
        1 => Message::Call(call),
        2 => Message::Bytes(call, bytes),
        3 => Message::End(call),
        4 => Message::Word(bytes),
        _ => return Err(crate::bad("a message of a kind this version does not know")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_come_out_as_they_went_in() {
        let all = [Message::Call(7), Message::Bytes(7, vec![7; 70_000]), Message::Word(b"{}".into()), Message::End(7)];
        let mut link = Vec::new();
        all.iter().for_each(|message| write(&mut link, message).unwrap());
        let mut from = link.as_slice();
        for message in &all {
            assert_eq!(read(&mut from).unwrap(), *message);
        }
        assert!(read(&mut from).is_err());
        assert!(
            read(&mut &[2, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff][..]).is_err(),
            "it would take four gigabytes for that"
        );
        assert!(read(&mut &[9; 9][..]).is_err());
    }

    #[test]
    fn the_keys_differ() {
        let of = [7; 32];
        assert_ne!(key(&of), of);
        assert_ne!(word(&of), key(&of).iter().map(|byte| format!("{byte:02x}")).collect::<String>());
        assert_ne!(word(&of), word(&[8; 32]));
    }
}

//! What the agent on the old server and the receiver on Virtax say to each other.
//!
//! Every message is a head of 24 bytes and then its bytes, if it has any. The agent speaks first and the receiver
//! answers a `Hello`, a `Sync` and a `Cut`, in order. Everything else goes one way, so the link's delay is not paid for
//! each chunk.

pub mod follow;
pub mod mapper;
#[cfg(target_os = "linux")]
pub mod netlink;
pub mod postgres;
pub mod seal;
pub mod tunnel;

use std::io::{self, Read, Write};

/// A disk is copied, marked and hashed in chunks of this many bytes. The last chunk of a disk may be shorter.
pub const CHUNK: usize = 64 << 10;
/// The most bytes one `Data` carries.
pub const MOST_DATA: usize = 1 << 20;
/// Goes up when the messages change, so that an agent and a receiver that differ say so and stop.
pub const VERSION: u64 = 2;
/// Which move a connection belongs to, made up by the agent when the move starts.
pub type MoveId = [u8; 16];
/// The first half of a chunk's BLAKE3 hash, or of a whole disk's.
pub type Hash = [u8; 16];

/// What the agent has on the old server's disk while it lands: the link comes first, which has a fence put up around a
/// server that starts with it. The copy has them too, and must never start with them.
pub const FENCE: [&str; 5] = [
    "/etc/systemd/system/sysinit.target.wants/touchdown-fence.service",
    "/etc/systemd/system/touchdown-fence.service",
    "/etc/touchdown-fence",
    "/etc/systemd/system/multi-user.target.wants/touchdown-way-on.service",
    "/etc/systemd/system/touchdown-way-on.service",
];

const MAGIC: [u8; 3] = *b"TD1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// To the receiver. `a` is the disk's size and `b` the version. Its bytes are the move's id and the disk's name.
    Hello = 1,
    /// To the receiver: the bytes of the disk from chunk `a` on.
    Data = 2,
    /// To the receiver: `b` chunks from chunk `a` on are blank.
    Blank = 3,
    /// To the receiver: answer with a `Synced` of the same `a` when everything so far would outlast a power cut.
    Sync = 4,
    /// To the receiver: as `Sync`, then read back all that came since the last cut, and answer with a `CutDone`.
    Cut = 5,
    /// To the agent. `a` is 1 when the receiver still has this move's copy, and 0 when its disk is blank.
    Welcome = 6,
    /// To the agent, as the answer to the `Sync` with the same `a`.
    Synced = 7,
    /// To the agent, as the answer to the `Cut` with the same `a`. Its bytes are the hash of the copy.
    CutDone = 8,
    /// To the agent: the receiver cannot go on. Its bytes say why.
    Failed = 9,
    /// To the agent, every second: the receiver is there, and may be busy. Whatever is in between may go on answering for
    /// a machine that is gone, and so the link itself does not tell.
    Here = 10,
}

impl TryFrom<u8> for Kind {
    type Error = io::Error;
    fn try_from(byte: u8) -> io::Result<Self> {
        Ok(match byte {
            1 => Self::Hello,
            2 => Self::Data,
            3 => Self::Blank,
            4 => Self::Sync,
            5 => Self::Cut,
            6 => Self::Welcome,
            7 => Self::Synced,
            8 => Self::CutDone,
            9 => Self::Failed,
            10 => Self::Here,
            _ => return Err(bad("a message of a kind this version does not know")),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub kind: Kind,
    pub a: u64,
    pub b: u64,
    /// How many bytes follow.
    pub bytes: u32,
}

pub fn bad(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.into())
}

pub fn write(to: &mut impl Write, kind: Kind, a: u64, b: u64, bytes: &[u8]) -> io::Result<()> {
    let mut head = [0; 24];
    head[..3].copy_from_slice(&MAGIC);
    head[3] = kind as u8;
    head[4..8].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
    head[8..16].copy_from_slice(&a.to_le_bytes());
    head[16..].copy_from_slice(&b.to_le_bytes());
    to.write_all(&head)?;
    to.write_all(bytes)
}

/// Reads a head, and refuses one that says more bytes follow than any message has.
pub fn read_head(from: &mut impl Read) -> io::Result<Head> {
    let mut head = [0; 24];
    from.read_exact(&mut head)?;
    if head[..3] != MAGIC {
        return Err(bad("the other side does not speak Touchdown"));
    }
    let word = |at: usize| u64::from_le_bytes(head[at..at + 8].try_into().unwrap());
    let read = Head {
        kind: head[3].try_into()?,
        a: word(8),
        b: word(16),
        bytes: u32::from_le_bytes(head[4..8].try_into().unwrap()),
    };
    if read.bytes as usize > MOST_DATA {
        return Err(bad("a message longer than any may be"));
    }
    Ok(read)
}

pub fn hash(chunk: &[u8]) -> Hash {
    half(blake3::hash(chunk))
}

/// The hash of a whole disk, from the hashes of its chunks in order.
pub fn hash_of_hashes(chunks: &[Hash]) -> Hash {
    half(blake3::hash(chunks.as_flattened()))
}

fn half(hash: blake3::Hash) -> Hash {
    hash.as_bytes()[..16].try_into().unwrap()
}

/// How many chunks a disk of this many bytes has.
pub fn chunks(size: u64) -> u64 {
    size.div_ceil(CHUNK as u64)
}

/// How many bytes `count` chunks from `first` on have, on a disk of `size` bytes.
pub fn length(size: u64, first: u64, count: u64) -> u64 {
    let chunk = CHUNK as u64;
    (first + count).saturating_mul(chunk).min(size) - (first * chunk).min(size)
}

/// The hashes of a blank disk of this many bytes.
pub fn blank_hashes(size: u64) -> Vec<Hash> {
    let mut hashes = vec![hash(&[0; CHUNK]); chunks(size) as usize];
    if let Some(last) = hashes.last_mut() {
        *last = hash(&vec![0; length(size, chunks(size) - 1, 1) as usize]);
    }
    hashes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_comes_out_as_it_went_in() {
        let mut link = Vec::new();
        write(&mut link, Kind::Data, 7, 9, b"abc").unwrap();
        let mut from = link.as_slice();
        let head = read_head(&mut from).unwrap();
        assert_eq!((head.kind, head.a, head.b, head.bytes), (Kind::Data, 7, 9, 3));
        assert_eq!(from, b"abc");
    }

    #[test]
    fn a_head_that_is_wrong_is_refused() {
        let mut link = Vec::new();
        write(&mut link, Kind::Sync, 0, 0, &[]).unwrap();
        for (at, byte) in [(0, b'X'), (3, 77), (7, 0xff)] {
            let mut broken = link.clone();
            broken[at] = byte;
            assert!(read_head(&mut broken.as_slice()).is_err(), "byte {at}");
        }
        assert!(read_head(&mut &link[..23]).is_err());
    }

    #[test]
    fn the_last_chunk_may_be_short() {
        let size = 3 * CHUNK as u64 + 512;
        assert_eq!(chunks(size), 4);
        assert_eq!(length(size, 3, 1), 512);
        assert_eq!(length(size, 0, 4), size);
        let blank = blank_hashes(size);
        assert_eq!(blank.len(), 4);
        assert_ne!(blank[2], blank[3]);
        assert_eq!(blank[3], hash(&[0; 512]));
    }
}

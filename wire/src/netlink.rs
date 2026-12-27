//! Asks the kernel in its own words, for what no program on the server may be there to ask.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

/// On the kind of a part that is made of parts.
pub const NESTED: u16 = 1 << 15;
const ERROR: u16 = 2;
const DONE: u16 = 3;
/// How many bytes every message begins with.
const HEAD: usize = 16;

/// Writes one part of a message: its length, its kind and its bytes, up to the next multiple of four.
pub fn put(to: &mut Vec<u8>, kind: u16, bytes: &[u8]) {
    to.extend((bytes.len() as u16 + 4).to_ne_bytes());
    to.extend(kind.to_ne_bytes());
    to.extend(bytes);
    to.resize(to.len().next_multiple_of(4), 0);
}

/// The parts of a message, or of a part.
pub fn parts(mut all: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    std::iter::from_fn(move || {
        let head = all.first_chunk::<4>()?;
        let length = usize::from(u16::from_ne_bytes([head[0], head[1]]));
        let kind = u16::from_ne_bytes([head[2], head[3]]) & !(NESTED | 1 << 14);
        let bytes = all.get(4..length)?;
        all = all.get(length.next_multiple_of(4)..).unwrap_or_default();
        Some((kind, bytes))
    })
}

pub struct Netlink(OwnedFd);

impl Netlink {
    /// A way to the part of the kernel that has this number.
    pub fn open(to: i32) -> io::Result<Self> {
        // SAFETY: plain numbers, and what comes back is checked.
        let socket = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, to) };
        if socket < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: it was just opened, and nobody else has it.
        let socket = unsafe { OwnedFd::from_raw_fd(socket) };
        let wait = libc::timeval { tv_sec: 5, tv_usec: 0 };
        let (at, size) = ((&raw const wait).cast(), size_of_val(&wait) as libc::socklen_t);
        // SAFETY: the option takes a `timeval`, which lives across the call.
        if unsafe { libc::setsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVTIMEO, at, size) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(socket))
    }

    /// Sends one message, and answers what came back until the kernel says that this was all. `all` asks for a list.
    pub fn ask(&self, kind: u16, all: bool, body: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        const REQUEST: u16 = 1;
        const ACKNOWLEDGE: u16 = 4;
        const LIST: u16 = 0x300;
        // A list has an end of its own.
        let flags = REQUEST | if all { LIST } else { ACKNOWLEDGE };
        let mut message = Vec::new();
        message.extend(((HEAD + body.len()) as u32).to_ne_bytes());
        message.extend(kind.to_ne_bytes());
        message.extend(flags.to_ne_bytes());
        message.extend([0; 8]);
        message.extend(body);
        // SAFETY: the bytes live across the call.
        let sent = unsafe { libc::send(self.0.as_raw_fd(), message.as_ptr().cast(), message.len(), 0) };
        if sent < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut answers = Vec::new();
        loop {
            let mut room = vec![0u8; 64 << 10];
            // SAFETY: as much room as is said, which lives across the call.
            let got = unsafe { libc::recv(self.0.as_raw_fd(), room.as_mut_ptr().cast(), room.len(), 0) };
            if got < 0 {
                return Err(io::Error::last_os_error());
            }
            if read(&room[..got as usize], &mut answers)? {
                return Ok(answers);
            }
        }
    }
}

/// Reads the messages that came at once, and answers whether that was the last of it.
fn read(mut all: &[u8], answers: &mut Vec<Vec<u8>>) -> io::Result<bool> {
    while let Some(head) = all.first_chunk::<HEAD>() {
        let length = u32::from_ne_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let body = all.get(HEAD..length).ok_or_else(|| crate::bad("the kernel's answer ends early"))?;
        // Nought is the word that all went well, and so is a list's end without a number.
        let how = body.first_chunk().map_or(0, |bytes| i32::from_ne_bytes(*bytes));
        match u16::from_ne_bytes([head[4], head[5]]) {
            ERROR | DONE if how < 0 => return Err(io::Error::from_raw_os_error(-how)),
            ERROR | DONE => return Ok(true),
            _ => answers.push(body.to_vec()),
        }
        all = all.get(length.next_multiple_of(4)..).unwrap_or_default();
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_come_out_as_they_went_in() {
        let mut all = Vec::new();
        put(&mut all, 3, b"abcde");
        put(&mut all, NESTED | 9, &[7; 4]);
        assert_eq!(all.len() % 4, 0);
        let read: Vec<_> = parts(&all).collect();
        assert_eq!(read, [(3, &b"abcde"[..]), (9, &[7; 4][..])]);
        assert_eq!(parts(&all[..6]).count(), 0, "one that ends early is not read");
    }

    #[test]
    fn an_answer_ends_where_the_kernel_says_so() {
        let message = |kind: u16, body: &[u8]| {
            let mut bytes = ((HEAD + body.len()) as u32).to_ne_bytes().to_vec();
            bytes.extend(kind.to_ne_bytes());
            bytes.extend([0; 10]);
            bytes.extend(body);
            bytes
        };
        let mut answers = Vec::new();
        assert!(!read(&[message(20, b"four"), message(20, b"more")].concat(), &mut answers).unwrap());
        assert_eq!(answers, [b"four", b"more"]);
        assert!(read(&message(DONE, &0i32.to_ne_bytes()), &mut answers).unwrap());
        let refused = read(&message(ERROR, &(-libc::ENOENT).to_ne_bytes()), &mut answers).unwrap_err();
        assert_eq!(refused.raw_os_error(), Some(libc::ENOENT));
        assert!(read(&message(20, b"four")[..18], &mut answers).is_err());
    }
}

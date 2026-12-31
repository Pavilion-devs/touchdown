//! Keeps what goes over the link secret, and strangers off it.
//!
//! The link is a Noise handshake, `NNpsk0`, and then frames of at most 64 KiB. Both sides hold a key that was made for
//! this one move and reached them by safe ways: SSH, and Virtax's own API. Who does not have it gets no answer. Each
//! link has keys of its own besides, so one that leaks later does not open what was recorded before.

use std::io::{self, Read, Write};
use std::sync::Arc;

use snow::{Builder, HandshakeState, StatelessTransportState};

pub type Key = [u8; 32];

pub(crate) const NOISE: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";
const PROLOGUE: &[u8] = b"touchdown";
/// The longest frame Noise knows, and how much of it is its tag.
const FRAME: usize = 65535;
const TAG: usize = 16;
/// Both messages of the handshake are this long: a key made for this link, and a tag.
const HAND: usize = 32 + TAG;

/// A key as it is handed on: a line of 64 hexadecimal digits.
pub fn key(line: &str) -> io::Result<Key> {
    let line = line.trim();
    let mut key = [0; 32];
    if line.len() != 64 || !line.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(crate::bad("the key is not a line of 64 hexadecimal digits"));
    }
    for (byte, digits) in key.iter_mut().zip(line.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(digits).unwrap(), 16).unwrap();
    }
    Ok(key)
}

/// What came was changed on the way, or is not from who holds the key. Not `InvalidData`: that would mean that the
/// other side is to blame, and here it is the link.
fn broken(why: snow::Error) -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, format!("the link is not what it should be: {why}"))
}

fn builder(key: &Key) -> io::Result<Builder<'_>> {
    let builder = Builder::new(NOISE.parse().map_err(broken)?);
    builder.psk(0, key).and_then(|builder| builder.prologue(PROLOGUE)).map_err(broken)
}

/// Starts a link, as the agent does.
pub fn call<R: Read, W: Write>(mut from: R, mut to: W, key: &Key) -> io::Result<(Open<R>, Seal<W>)> {
    let mut hands = builder(key)?.build_initiator().map_err(broken)?;
    say(&mut hands, &mut to)?;
    hear(&mut hands, &mut from)?;
    let (from, mut to) = halves(hands, from, to)?;
    // The other side waits for this, as the first message could be one that a stranger recorded.
    to.frame()?;
    to.to.flush()?;
    Ok((from, to))
}

/// Answers a link, as the receiver does. Only who holds the key gets through.
pub fn answer<R: Read, W: Write>(from: R, to: W, key: &Key) -> io::Result<(Open<R>, Seal<W>)> {
    answer_one_of(from, to, &[*key]).map(|(_, from, to)| (from, to))
}

/// The same for who holds one of these keys, and says which.
pub fn answer_one_of<R: Read, W: Write>(mut from: R, mut to: W, keys: &[Key]) -> io::Result<(usize, Open<R>, Seal<W>)> {
    let mut message = [0; HAND];
    from.read_exact(&mut message)?;
    let mut last = io::Error::from(io::ErrorKind::PermissionDenied);
    for (which, key) in keys.iter().enumerate() {
        let mut hands = builder(key)?.build_responder().map_err(broken)?;
        if let Err(why) = hands.read_message(&message, &mut []) {
            last = broken(why);
            continue;
        }
        say(&mut hands, &mut to)?;
        let (mut from, to) = halves(hands, from, to)?;
        if !from.frame()? {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        return Ok((which, from, to));
    }
    Err(last)
}

fn say(hands: &mut HandshakeState, to: &mut impl Write) -> io::Result<()> {
    let mut message = [0; HAND];
    hands.write_message(&[], &mut message).map_err(broken)?;
    to.write_all(&message)?;
    to.flush()
}

fn hear(hands: &mut HandshakeState, from: &mut impl Read) -> io::Result<()> {
    let mut message = [0; HAND];
    from.read_exact(&mut message)?;
    hands.read_message(&message, &mut []).map(drop).map_err(broken)
}

fn halves<R, W>(hands: HandshakeState, from: R, to: W) -> io::Result<(Open<R>, Seal<W>)> {
    let keys = Arc::new(hands.into_stateless_transport_mode().map_err(broken)?);
    let open =
        Open { from, keys: keys.clone(), number: 0, sealed: vec![0; FRAME], plain: vec![0; FRAME], at: 0, end: 0 };
    let seal = Seal { to, keys, number: 0, plain: Vec::with_capacity(FRAME - TAG), sealed: vec![0; 2 + FRAME] };
    Ok((open, seal))
}

/// The way out. What is written goes when a frame is full, or on `flush`.
pub struct Seal<W> {
    to: W,
    keys: Arc<StatelessTransportState>,
    number: u64,
    plain: Vec<u8>,
    sealed: Vec<u8>,
}

impl<W: Write> Seal<W> {
    pub fn get_ref(&self) -> &W {
        &self.to
    }

    pub fn get_mut(&mut self) -> &mut W {
        &mut self.to
    }

    fn frame(&mut self) -> io::Result<()> {
        let length = self.keys.write_message(self.number, &self.plain, &mut self.sealed[2..]).map_err(broken)?;
        self.sealed[..2].copy_from_slice(&(length as u16).to_le_bytes());
        self.number += 1;
        self.plain.clear();
        self.to.write_all(&self.sealed[..2 + length])
    }
}

impl<W: Write> Write for Seal<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.plain.len() == FRAME - TAG {
            self.frame()?;
        }
        let some = bytes.len().min(FRAME - TAG - self.plain.len());
        self.plain.extend_from_slice(&bytes[..some]);
        Ok(some)
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.plain.is_empty() {
            self.frame()?;
        }
        self.to.flush()
    }
}

/// The way in.
pub struct Open<R> {
    from: R,
    keys: Arc<StatelessTransportState>,
    number: u64,
    sealed: Vec<u8>,
    plain: Vec<u8>,
    at: usize,
    end: usize,
}

impl<R: Read> Open<R> {
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.from
    }

    /// Takes in the next frame, or answers that there is none.
    fn frame(&mut self) -> io::Result<bool> {
        let mut length = [0; 2];
        let some = loop {
            match self.from.read(&mut length) {
                Err(why) if why.kind() == io::ErrorKind::Interrupted => {}
                read => break read?,
            }
        };
        if some == 0 {
            return Ok(false);
        }
        self.from.read_exact(&mut length[some..])?;
        let sealed = &mut self.sealed[..u16::from_le_bytes(length) as usize];
        self.from.read_exact(sealed)?;
        self.end = self.keys.read_message(self.number, sealed, &mut self.plain).map_err(broken)?;
        self.at = 0;
        self.number += 1;
        Ok(true)
    }
}

impl<R: Read> Read for Open<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        while self.at == self.end {
            if !self.frame()? {
                return Ok(0);
            }
        }
        let some = bytes.len().min(self.end - self.at);
        bytes[..some].copy_from_slice(&self.plain[self.at..self.at + some]);
        self.at += some;
        Ok(some)
    }
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    use super::*;

    type Ends = (io::Result<(Open<TcpStream>, Seal<TcpStream>)>, io::Result<(Open<TcpStream>, Seal<TcpStream>)>);

    fn linked(caller: Key, answerer: Key) -> Ends {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let there = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (here, _) = listener.accept().unwrap();
        let answers = thread::spawn(move || answer(here.try_clone().unwrap(), here, &answerer));
        let calls = call(there.try_clone().unwrap(), there, &caller);
        (calls, answers.join().unwrap())
    }

    #[test]
    fn what_goes_in_comes_out() {
        let (Ok((mut from, mut to)), Ok((mut far_from, mut far_to))) = linked([7; 32], [7; 32]) else {
            panic!("no link");
        };
        let long: Vec<u8> = (0..300_001).map(|at: u32| (at * 7 / 3) as u8).collect();
        let sent = long.clone();
        let writes = thread::spawn(move || {
            to.write_all(b"short").unwrap();
            to.flush().unwrap();
            to.write_all(&sent).unwrap();
            to.flush().unwrap();
            to.get_ref().shutdown(std::net::Shutdown::Write).unwrap();
        });
        let mut short = [0; 5];
        far_from.read_exact(&mut short).unwrap();
        assert_eq!(&short, b"short");
        let mut rest = Vec::new();
        far_from.read_to_end(&mut rest).unwrap();
        assert!(rest == long);
        writes.join().unwrap();
        far_to.write_all(b"back").unwrap();
        far_to.flush().unwrap();
        let mut back = [0; 4];
        from.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"back");
    }

    #[test]
    fn a_stranger_gets_no_answer() {
        let (calls, answers) = linked([7; 32], [8; 32]);
        assert!(calls.is_err() && answers.is_err());
    }

    /// Remembers what was written to it.
    struct Recorded(Vec<u8>, usize);
    impl Read for &mut Recorded {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            let some = bytes.len().min(self.0.len() - self.1);
            bytes[..some].copy_from_slice(&self.0[self.1..self.1 + some]);
            self.1 += some;
            Ok(some)
        }
    }

    #[test]
    fn a_recorded_link_played_again_is_refused() {
        // All that an agent once said, up to its first frame.
        let key = [7; 32];
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let there = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (here, _) = listener.accept().unwrap();
        let mut heard = Vec::new();
        let calls = thread::spawn(move || drop(call(there.try_clone().unwrap(), there, &key)));
        struct Tap<'a>(TcpStream, &'a mut Vec<u8>);
        impl Read for Tap<'_> {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                let some = self.0.read(bytes)?;
                self.1.extend_from_slice(&bytes[..some]);
                Ok(some)
            }
        }
        answer(Tap(here.try_clone().unwrap(), &mut heard), here, &key).unwrap();
        calls.join().unwrap();
        let mut again = Recorded(heard, 0);
        assert!(answer(&mut again, Vec::new(), &key).is_err());
        assert_eq!(again.1, again.0.len(), "it was refused before its end, so this shows nothing");
    }

    #[test]
    fn a_changed_byte_breaks_the_link_and_blames_nobody() {
        let (Ok((_, mut to)), Ok((mut far_from, _))) = linked([7; 32], [7; 32]) else {
            panic!("no link");
        };
        to.plain.extend_from_slice(b"hello");
        let length = to.keys.write_message(to.number, &to.plain, &mut to.sealed[2..]).unwrap();
        to.sealed[..2].copy_from_slice(&(length as u16).to_le_bytes());
        to.sealed[4] ^= 1;
        to.to.write_all(&to.sealed[..2 + length]).unwrap();
        let why = far_from.read(&mut [0; 5]).unwrap_err();
        assert_eq!(why.kind(), io::ErrorKind::ConnectionAborted);
    }

    #[test]
    fn a_key_is_read_or_refused() {
        assert_eq!(key(&format!("{}\n", "0f".repeat(32))).unwrap(), [15; 32]);
        for wrong in ["", "0f", &"0g".repeat(32), &"0f".repeat(33), &"é".repeat(32)] {
            assert!(key(wrong).is_err(), "{wrong}");
        }
    }
}

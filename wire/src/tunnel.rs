//! The tunnel by which the old server passes on to the new one whoever still comes to its address.
//!
//! It is WireGuard, in the kernels of both, with keys that were made for this one move. `wg` is not on most servers, so
//! the kernel is told in its own words (generic netlink, as in the kernel's `include/uapi/linux/wireguard.h`).

use std::fmt;
use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

/// What the tunnel is called on both servers.
pub const NAME: &str = "touchdown";
/// The UDP port at which the new server waits for the old one.
pub const PORT: u16 = 17462;
/// What the tunnel adds to a packet, at the most.
pub const ADDS: u32 = 80;

/// One end's settings.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct End {
    /// Keys, as 64 hexadecimal digits each.
    pub private: String,
    pub peer: String,
    pub shared: String,
    /// Where the old server finds the new one, as `HOST:PORT`. The new one learns from the first packet where the old one
    /// is.
    pub to: String,
    /// The network card that people come in by.
    pub card: String,
    /// The addresses of the old server.
    pub addresses: Vec<Ipv4Addr>,
    /// The WireGuard link of the old server's own by which it reaches Virtax, if it does that by one.
    pub carrier: Option<String>,
    /// How many connections the new server has to have room for in its kernel's list of them, or nothing if it does not
    /// keep one, and is not to begin with it.
    pub tracks: Option<u32>,
}

/// Without the keys, as what is written about a move may be shown around.
impl fmt::Debug for End {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(to, "a tunnel for {:?} at {} to {}", self.addresses, self.card, self.to)
    }
}

/// Makes the keys of both ends: the old server's, and the new one's.
pub fn pair() -> std::io::Result<[End; 2]> {
    let wrong = |why: snow::Error| std::io::Error::other(why.to_string());
    let make = || snow::Builder::new(crate::seal::NOISE.parse().map_err(wrong)?).generate_keypair().map_err(wrong);
    // Any private key will do as a secret that both share, as it is 32 bytes by chance.
    let (old, new, shared) = (make()?, make()?, make()?);
    let digits = |key: &[u8]| key.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let end = |own: &snow::Keypair, other: &snow::Keypair| End {
        private: digits(&own.private),
        peer: digits(&other.public),
        shared: digits(&shared.private),
        ..End::default()
    };
    Ok([end(&old, &new), end(&new, &old)])
}

#[cfg(target_os = "linux")]
pub use linux::{State, ends_of, listen, meet, remove, state};

#[cfg(target_os = "linux")]
mod linux {
    use std::io::{self, ErrorKind};
    use std::net::SocketAddr;
    use std::process::Command;

    use super::{ADDS, End, NAME};
    use crate::netlink::{NESTED, Netlink, parts, put};
    use crate::seal;

    // Of the kernel's `genetlink.h` and `wireguard.h`.
    const CTRL: u16 = 0x10;
    const GET_FAMILY: u8 = 3;
    const FAMILY_ID: u16 = 1;
    const FAMILY_NAME: u16 = 2;
    const GET_DEVICE: u8 = 0;
    const SET_DEVICE: u8 = 1;
    mod device {
        pub const NAME: u16 = 2;
        pub const PRIVATE: u16 = 3;
        pub const FLAGS: u16 = 5;
        pub const PORT: u16 = 6;
        pub const MARK: u16 = 7;
        pub const PEERS: u16 = 8;
        pub const REPLACE_PEERS: u32 = 1;
    }
    mod peer {
        pub const PUBLIC: u16 = 1;
        pub const SHARED: u16 = 2;
        pub const FLAGS: u16 = 3;
        pub const ENDPOINT: u16 = 4;
        pub const KEEPALIVE: u16 = 5;
        pub const HEARD: u16 = 6;
        pub const RECEIVED: u16 = 7;
        pub const SENT: u16 = 8;
        pub const ALLOWED: u16 = 9;
        pub const REPLACE_ALLOWED: u32 = 2;
    }
    mod allowed {
        pub const FAMILY: u16 = 1;
        pub const ADDRESS: u16 = 2;
        pub const WIDTH: u16 = 3;
    }

    /// How the tunnel is doing.
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct State {
        /// Whether the other end has ever shown that it holds its key.
        pub met: bool,
        pub received: u64,
        pub sent: u64,
    }

    /// Makes this end, which waits at `port`, or at any with nought, and marks what it sends with `mark`. It meets nobody
    /// yet.
    pub fn listen(end: &End, port: u16, mark: u32) -> io::Result<()> {
        remove()?;
        // This has the kernel load its module, if it has one.
        ip(&["link", "add", "dev", NAME, "type", "wireguard"])?;
        let made = (|| {
            let mut say = Vec::new();
            put(&mut say, device::NAME, &name());
            put(&mut say, device::PRIVATE, &seal::key(&end.private)?);
            put(&mut say, device::PORT, &port.to_ne_bytes());
            put(&mut say, device::MARK, &mark.to_ne_bytes());
            Guard::open()?.ask(SET_DEVICE, false, &say)?;
            let takes = |card: &str| {
                let said = std::fs::read_to_string(format!("/sys/class/net/{card}/mtu")).unwrap_or_default();
                said.trim().parse().unwrap_or(1500u32)
            };
            // A card that takes longer packets than the way to the other server is no help. A link that this one leads
            // through takes shorter ones.
            let carrier = end.carrier.as_deref().map_or(1500, takes);
            let longest = takes(&end.card).min(carrier).min(1500).saturating_sub(ADDS).max(1280);
            ip(&["link", "set", "dev", NAME, "mtu", &longest.to_string(), "up"])
        })();
        if made.is_err() {
            let _ = remove();
        }
        made
    }

    /// Lets the other end in. One that knows where that is says hello at once, and again every 25 seconds, so that what
    /// lies between them keeps the way open. `to` is there on the old server only.
    pub fn meet(end: &End, to: Option<SocketAddr>) -> io::Result<()> {
        let mut other = Vec::new();
        put(&mut other, peer::PUBLIC, &seal::key(&end.peer)?);
        put(&mut other, peer::SHARED, &seal::key(&end.shared)?);
        put(&mut other, peer::FLAGS, &peer::REPLACE_ALLOWED.to_ne_bytes());
        // The new server has the old addresses, and visitors come from everywhere.
        let mut from = Vec::new();
        let everywhere = [(std::net::Ipv4Addr::UNSPECIFIED, 0)];
        let theirs: Vec<_> = end.addresses.iter().map(|address| (*address, 32)).collect();
        for (address, width) in if to.is_some() { theirs.as_slice() } else { &everywhere } {
            let mut one = Vec::new();
            put(&mut one, allowed::FAMILY, &(libc::AF_INET as u16).to_ne_bytes());
            put(&mut one, allowed::ADDRESS, &address.octets());
            put(&mut one, allowed::WIDTH, &[*width]);
            put(&mut from, NESTED, &one);
        }
        put(&mut other, peer::ALLOWED | NESTED, &from);
        if let Some(to) = to {
            put(&mut other, peer::ENDPOINT, &place(to));
            put(&mut other, peer::KEEPALIVE, &25u16.to_ne_bytes());
        }
        let mut peers = Vec::new();
        put(&mut peers, NESTED, &other);
        let mut say = Vec::new();
        put(&mut say, device::NAME, &name());
        // One that was there is taken for a stranger, so that the two say hello anew.
        put(&mut say, device::FLAGS, &device::REPLACE_PEERS.to_ne_bytes());
        put(&mut say, device::PEERS | NESTED, &peers);
        Guard::open()?.ask(SET_DEVICE, false, &say).map(drop)
    }

    /// How the tunnel is doing, or none if there is none.
    pub fn state() -> io::Result<Option<State>> {
        if !there() {
            return Ok(None);
        }
        let mut say = Vec::new();
        put(&mut say, device::NAME, &name());
        let mut state = State::default();
        for answer in Guard::open()?.ask(GET_DEVICE, true, &say)? {
            for (_, one) in parts(&answer).filter(|(kind, _)| *kind == device::PEERS).flat_map(|(_, all)| parts(all)) {
                for (kind, bytes) in parts(one) {
                    let number = |bytes: &[u8]| bytes.first_chunk().map_or(0, |bytes| u64::from_ne_bytes(*bytes));
                    match kind {
                        peer::HEARD => state.met |= number(bytes) != 0,
                        peer::RECEIVED => state.received = number(bytes),
                        peer::SENT => state.sent = number(bytes),
                        _ => {}
                    }
                }
            }
        }
        Ok(Some(state))
    }

    /// The UDP port at which any WireGuard link of this server waits, by its name, and where its other ends are, as far as
    /// they are reached by IPv4.
    pub fn ends_of(link: &str) -> io::Result<(u16, Vec<SocketAddr>)> {
        let mut say = Vec::new();
        put(&mut say, device::NAME, &[link.as_bytes(), &[0]].concat());
        let (mut port, mut far) = (0, Vec::new());
        for answer in Guard::open()?.ask(GET_DEVICE, true, &say)? {
            for (kind, bytes) in parts(&answer) {
                match kind {
                    device::PORT => port = bytes.first_chunk().map_or(0, |bytes| u16::from_ne_bytes(*bytes)),
                    device::PEERS => {
                        let ends =
                            parts(bytes).flat_map(|(_, one)| parts(one)).filter(|(kind, _)| *kind == peer::ENDPOINT);
                        far.extend(ends.filter_map(|(_, at)| placed(at)));
                    }
                    _ => {}
                }
            }
        }
        if port == 0 {
            return Err(io::Error::new(ErrorKind::NotFound, "it has no port yet"));
        }
        Ok((port, far))
    }

    /// Takes this end away, if it is there.
    pub fn remove() -> io::Result<()> {
        if there() { ip(&["link", "del", "dev", NAME]) } else { Ok(()) }
    }

    fn there() -> bool {
        std::path::Path::new("/sys/class/net").join(NAME).exists()
    }

    fn ip(words: &[&str]) -> io::Result<()> {
        let ran = Command::new("ip").args(words).output()?;
        let said = String::from_utf8_lossy(&ran.stderr);
        if ran.status.success() {
            return Ok(());
        }
        Err(io::Error::other(format!("`ip {}`: {}", words.join(" "), said.trim())))
    }

    fn name() -> Vec<u8> {
        [NAME.as_bytes(), &[0]].concat()
    }

    /// The other way round, for one of IPv4.
    fn placed(bytes: &[u8]) -> Option<SocketAddr> {
        let [k0, k1, p0, p1, a, b, c, d] = *bytes.first_chunk()?;
        (u16::from_ne_bytes([k0, k1]) == libc::AF_INET as u16)
            .then(|| SocketAddr::from(([a, b, c, d], u16::from_be_bytes([p0, p1]))))
    }

    /// An address as the kernel has it.
    fn place(at: SocketAddr) -> Vec<u8> {
        let mut bytes = Vec::new();
        match at {
            SocketAddr::V4(at) => {
                bytes.extend((libc::AF_INET as u16).to_ne_bytes());
                bytes.extend(at.port().to_be_bytes());
                bytes.extend(at.ip().octets());
                bytes.extend([0; 8]);
            }
            SocketAddr::V6(at) => {
                bytes.extend((libc::AF_INET6 as u16).to_ne_bytes());
                bytes.extend(at.port().to_be_bytes());
                bytes.extend(at.flowinfo().to_ne_bytes());
                bytes.extend(at.ip().octets());
                bytes.extend(at.scope_id().to_ne_bytes());
            }
        }
        bytes
    }

    /// The way to WireGuard in the kernel.
    struct Guard(Netlink, u16);

    impl Guard {
        fn open() -> io::Result<Self> {
            let mut guard = Self(Netlink::open(libc::NETLINK_GENERIC)?, CTRL);
            let mut say = Vec::new();
            put(&mut say, FAMILY_NAME, b"wireguard\0");
            let answers = guard.ask(GET_FAMILY, false, &say)?;
            let number = answers.iter().flat_map(|answer| parts(answer)).find(|(kind, _)| *kind == FAMILY_ID);
            let number = number.and_then(|(_, bytes)| bytes.first_chunk()).map(|bytes| u16::from_ne_bytes(*bytes));
            guard.1 = number.ok_or_else(|| io::Error::new(ErrorKind::Unsupported, "this kernel has no WireGuard"))?;
            Ok(guard)
        }

        /// Answers the parts of what came back. `all` asks for a list.
        fn ask(&self, what: u8, all: bool, parts: &[u8]) -> io::Result<Vec<Vec<u8>>> {
            let answers = self.0.ask(self.1, all, &[&[what, 1, 0, 0], parts].concat())?;
            // After four bytes that say what it is.
            Ok(answers.into_iter().map(|answer| answer.get(4..).unwrap_or_default().to_vec()).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_ends_know_each_other() {
        let [old, new] = pair().unwrap();
        assert_eq!(old.shared, new.shared);
        assert!(old.private != new.private && old.peer != new.peer && old.private != old.shared);
        for key in [&old.private, &old.peer, &old.shared, &new.private, &new.peer] {
            assert!(crate::seal::key(key).is_ok());
        }
        assert!(!format!("{old:?}").contains(&old.private), "a key would be written down");
    }
}

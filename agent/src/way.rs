//! Passes on who still comes to this server once it has moved. See `agent/ebpf/src/way.rs` for what the kernel does, and
//! `touchdown_wire::tunnel` for the tunnel.
//!
//! It is made before the server is held, as anything may go wrong with it, and does nothing until the landing is
//! committed. That is one entry in the kernel for this and for the fence, so there is no moment in which people are led
//! away from a server that serves. Then `open` has the tunnel say hello, once the new server can hear it.

use std::collections::HashMap;
use std::ffi::CString;
use std::fs::{self, File};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use aya::maps::{Array, Map, MapData};
use aya::programs::SchedClassifier;
use aya::programs::tc::{self, NlOptions, TcAttach, TcAttachType, TcError};
use aya::{Ebpf, EbpfLoader, include_bytes_aligned};
use touchdown_wire::netlink::Netlink;
use touchdown_wire::tunnel::{self, End};

use crate::fence::{self, Friend, PINS, Unsaid};

static PROGRAMS: &[u8] = include_bytes_aligned!(concat!(env!("OUT_DIR"), "/touchdown-way-ebpf"));
const ON: &str = "way_on";
/// How many addresses the kernel's part has room for.
const MOST: usize = 8;
/// How many words of 4 bytes the kernel's part keeps of a packet.
const WORDS: usize = 20;

/// Where the tunnel leads. Looked up while names can still be, and by IPv4, as the visitors are too.
pub fn far(end: &End) -> Result<SocketAddr> {
    let all = end.to.to_socket_addrs().with_context(|| end.to.clone())?;
    all.into_iter().find(SocketAddr::is_ipv4).with_context(|| format!("{} has no address of IPv4", end.to))
}

/// The WireGuard link of this server's own by which it reaches an address, if it does. What that link gets comes to the card
/// like everybody else's, and if it were passed on, the tunnel would lead nowhere.
pub fn carrier(to: IpAddr) -> Result<Option<String>> {
    // Without `ip` there is no tunnel either, which is told when one is wanted.
    let Ok(route) = Command::new("ip").args(["route", "get", &to.to_string()]).output() else { return Ok(None) };
    let route = String::from_utf8_lossy(&route.stdout);
    let Some(link) = leaves_by(&route) else { return Ok(None) };
    let about = Path::new("/sys/class/net").join(link);
    ensure!(
        !about.join("tun_flags").exists(),
        "this server reaches Virtax by {link}, a tunnel that one of its programs keeps open. That one is cut off with all \
         others when the server is held, so its last blocks would not get there. A link of WireGuard in the kernel can do it"
    );
    let kind = fs::read_to_string(about.join("uevent")).unwrap_or_default();
    Ok(kind.lines().any(|line| line == "DEVTYPE=wireguard").then(|| link.to_owned()))
}

/// The card in what `ip route get` says.
fn leaves_by(route: &str) -> Option<&str> {
    let mut words = route.split_whitespace();
    words.find(|word| *word == "dev")?;
    words.next()
}

/// Puts all of it in place around a fence that is there. It passes nobody on yet.
pub fn build(end: &End, ssh: &str) -> Result<()> {
    let built = make(end, ssh);
    if built.is_err() {
        let _ = remove();
    }
    built
}

fn make(end: &End, ssh: &str) -> Result<()> {
    let card = end.card.as_str();
    let about = |what: &str| fs::read_to_string(format!("/sys/class/net/{card}/{what}"));
    let kind = about("type").with_context(|| format!("there is no network card {card}"))?;
    ensure!(kind.trim() == "1", "{card} is not an Ethernet card");
    ensure!(
        (1..=MOST).contains(&end.addresses.len()),
        "{} addresses, and from 1 to {MOST} will do",
        end.addresses.len()
    );
    let mut own = [0u32; MOST];
    for (to, address) in own.iter_mut().zip(&end.addresses) {
        *to = u32::from_ne_bytes(address.octets());
    }
    // After a start it may come later than this, which is tried again until it is there.
    let carrier = end.carrier.as_deref().map(|link| {
        tunnel::ends_of(link).with_context(|| format!("{link}, by which this server reaches Virtax, is not there"))
    });
    let (carrier, leads) = carrier.transpose()?.unwrap_or_default();
    // Of more than these only the port is known, and it has to stay the same.
    let mut hops = [Friend::default(); 4];
    for (to, at) in hops.iter_mut().zip(&leads) {
        *to = Friend::at(at.ip(), at.port());
    }
    tunnel::listen(end, 0, 0).context("the tunnel to the new server")?;
    let number = |name: &str| -> Result<u32> {
        Ok(fs::read_to_string(format!("/sys/class/net/{name}/ifindex"))?.trim().parse()?)
    };
    let far = far(end)?;
    let mut programs = EbpfLoader::new()
        .override_global("FRIEND", &Friend::read(ssh)?, true)
        .override_global("FAR", &Friend::at(far.ip(), far.port()), true)
        .override_global("TUNNEL", &number(tunnel::NAME)?, true)
        .override_global("CARD", &number(card)?, true)
        .override_global("CARRIER", &carrier, true)
        .override_global("HOPS", &hops, true)
        .override_global("OWN", &own, true)
        .map_pin_path("DECISION", Path::new(PINS).join("DECISION"))
        .map_pin_path("RAISED", Path::new(PINS).join("RAISED"))
        .map_pin_path("KNOCKS", Path::new(PINS).join("KNOCKS"))
        .map_pin_path("OPEN", Path::new(PINS).join("OPEN"))
        .map_pin_path("PASSED", Path::new(PINS).join("PASSED"))
        .map_pin_path("COMERS", Path::new(PINS).join("COMERS"))
        .load(PROGRAMS)
        .context("loading the way to the new server into the kernel")?;
    // The way back first, though nothing takes either of them yet.
    attach(&mut programs, "way_back", tunnel::NAME)?;
    attach(&mut programs, ON, card)
}

/// Has the kernel run a program for all that arrives at a card, also when nobody holds on to it.
fn attach(programs: &mut Ebpf, name: &str, card: &str) -> Result<()> {
    let program: &mut SchedClassifier = programs.program_mut(name).context("a program is missing")?.try_into()?;
    program.load().with_context(|| format!("the kernel refused {name}"))?;
    // It may be there for something else.
    let at = CString::new(card)?;
    match tc::qdisc_add_clsact(at.as_c_str()) {
        Err(TcError::NetlinkError(why)) if why.raw_os_error() == Some(libc::EEXIST) => {}
        made => made.with_context(|| format!("a place for {name} at {card}"))?,
    }
    // Before all others, as what they do to a packet is this server's business and not the new one's.
    let options = NlOptions { priority: 1, ..NlOptions::default() };
    let link = program
        .attach(at.as_c_str(), TcAttach::Netlink { parent: TcAttachType::Ingress.into(), options })
        .with_context(|| format!("{name} at {card}"))?;
    // It would be taken away with the link.
    std::mem::forget(program.take_link(link)?);
    Ok(())
}

/// Whether this server passes people on, or is about to.
pub fn there() -> bool {
    Path::new(PINS).join("OPEN").exists()
}

fn array<T: aya::Pod>(name: &str) -> Result<Array<MapData, T>> {
    let map = MapData::from_pin(Path::new(PINS).join(name)).with_context(|| name.to_owned())?;
    Ok(Map::Array(map).try_into()?)
}

/// For how many milliseconds it waits for the answer to each hello. One that comes later finds nobody who said that hello, so
/// the first of them is enough for the far side of the earth, and the others for a line that is slower still.
const HELLOS: [u64; 4] = [500, 1000, 2000, 4000];

/// Lets people through, now that the new server is open. Answers whether that one was met.
pub fn open(end: &End) -> Result<bool> {
    // By itself WireGuard says hello again only after five seconds, and people wait. In 3 of our landings the first one was
    // lost, or its answer.
    let mut met = false;
    for wait in HELLOS.map(Duration::from_millis) {
        tunnel::meet(end, Some(far(end)?)).context("meeting the new server")?;
        let said = Instant::now();
        while !met && said.elapsed() < wait {
            thread::sleep(Duration::from_millis(20));
            met = tunnel::state()?.is_some_and(|state| state.met);
        }
        if met {
            break;
        }
    }
    // Not before, as the first packets of those who come are kept until then, and would be lost with a hello.
    array::<u32>("OPEN")?.set(0, &1, 0)?;
    // Whoever is not knocked for does so again by themselves.
    let _ = if met { knock() } else { forget() };
    Ok(met)
}

/// The first packets that arrived while nobody got in.
fn knocks() -> Result<aya::maps::HashMap<MapData, [u32; 3], [u32; 1 + WORDS]>> {
    Ok(Map::HashMap(MapData::from_pin(Path::new(PINS).join("KNOCKS"))?).try_into()?)
}

/// Forgets those.
pub fn forget() -> Result<()> {
    let mut knocks = knocks()?;
    for who in knocks.keys().flatten().collect::<Vec<_>>() {
        let _ = knocks.remove(&who);
    }
    Ok(())
}

/// Sends them to the new server, once.
fn knock() -> Result<()> {
    let knocks = knocks()?;
    // Straight to the card of the tunnel. By the server's own routes they would come back to itself.
    // SAFETY: a plain call.
    let socket = unsafe { libc::socket(libc::AF_PACKET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    ensure!(socket >= 0, std::io::Error::last_os_error());
    // SAFETY: it was just opened, and nobody else has it.
    let socket = unsafe { OwnedFd::from_raw_fd(socket) };
    // SAFETY: all zeros are a valid one.
    let mut to: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
    to.sll_family = libc::AF_PACKET as u16;
    to.sll_protocol = (libc::ETH_P_IP as u16).to_be();
    to.sll_ifindex = fs::read_to_string(format!("/sys/class/net/{}/ifindex", tunnel::NAME))?.trim().parse()?;
    for (_, kept) in knocks.iter().flatten() {
        let Some(packet) = whole(&kept) else { continue };
        let (at, size) = ((&raw const to).cast(), size_of_val(&to) as libc::socklen_t);
        // SAFETY: the packet and the address live across the call, and the sizes are theirs.
        unsafe { libc::sendto(socket.as_raw_fd(), packet.as_ptr().cast(), packet.len(), 0, at, size) };
    }
    forget()
}

/// The first packet of a connection as it has to be on the wire, from what the kernel kept of it. It may have come with
/// something to say already, which is left out, and with sums that a virtual card had still left to do.
fn whole(kept: &[u32; 1 + WORDS]) -> Option<Vec<u8>> {
    const TCP_AT: usize = 20;
    let words = kept.get(1..)?.get(..kept[0] as usize).filter(|words| words.len() >= 10)?;
    let mut packet: Vec<u8> = words.iter().flat_map(|word| word.to_ne_bytes()).collect();
    let size = packet.len() as u16;
    packet[2..4].copy_from_slice(&size.to_be_bytes());
    packet[10..12].fill(0);
    let sum = checksum(&packet[..TCP_AT]);
    packet[10..12].copy_from_slice(&sum.to_be_bytes());
    packet[TCP_AT + 16..TCP_AT + 18].fill(0);
    let mut summed = packet[12..].to_vec();
    summed.extend([0, libc::IPPROTO_TCP as u8]);
    summed.extend((size - TCP_AT as u16).to_be_bytes());
    let sum = checksum(&summed);
    packet[TCP_AT + 16..TCP_AT + 18].copy_from_slice(&sum.to_be_bytes());
    Some(packet)
}

/// As IP and TCP have it. The bytes are an even number.
fn checksum(bytes: &[u8]) -> u16 {
    let mut sum: u32 = bytes.as_chunks().0.iter().map(|two| u32::from(u16::from_be_bytes(*two))).sum();
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// For how many seconds those have been counted who come by the old address, and whether that began anew after the landing,
/// as the kernel forgets them when the server stops.
pub fn counted_for() -> (u64, bool) {
    let up = now();
    // The clock may have been set since.
    fence::committed_ago().map_or((up, true), |ago| (ago.min(up), false))
}

/// In seconds since the server's start.
fn now() -> u64 {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: the time is written to where it says, which lives across the call.
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &raw mut now) };
    now.tv_sec as u64
}

/// Who still came by the old address.
pub struct Visitor {
    pub from: Ipv4Addr,
    pub connections: u64,
    pub seconds_ago: u64,
}

/// How many connections came, how many seconds ago the last one did, and from where, with who came most often first.
pub fn visitors() -> Result<(u64, Option<u64>, Vec<Visitor>)> {
    let passed = array::<u64>("PASSED")?;
    let (number, last) = (passed.get(&0, 0)?, passed.get(&1, 0)?);
    let comers = Map::LruHashMap(MapData::from_pin(Path::new(PINS).join("COMERS")).context("COMERS")?);
    let comers: aya::maps::HashMap<_, u32, [u64; 2]> = comers.try_into()?;
    let now = now();
    let ago = |then: u64| now.saturating_sub(then / 1_000_000_000);
    // One may be forgotten while they are read, and is not missed.
    let mut all: Vec<Visitor> = comers
        .iter()
        .flatten()
        .map(|(from, [connections, last])| Visitor {
            from: from.to_ne_bytes().into(),
            connections,
            seconds_ago: ago(last),
        })
        .collect();
    all.sort_by_key(|visitor| (std::cmp::Reverse(visitor.connections), visitor.seconds_ago));
    Ok((number, (number > 0).then(|| ago(last)), all))
}

/// Takes all of it away. What is pinned goes with the fence.
pub fn remove() -> Result<()> {
    for card in fs::read_dir("/sys/class/net")?.flatten() {
        let Ok(card) = CString::new(card.file_name().into_encoded_bytes()) else { continue };
        // Most have none, and say so by an error.
        let _ = tc::qdisc_detach_program(card.as_c_str(), TcAttachType::Ingress.into(), ON);
    }
    tunnel::remove().context("taking the tunnel away")
}

/// Ends the connections that people still have with this server and its containers, who would else wait for an answer
/// that never comes. The kernel tells them, as when a program is killed. Answers how many those were. Left alone is what the
/// fence lets through: SSH from where the user is, who may just have come again to find out how the landing ended.
///
/// But the kernel does not tell all of them. If the program answered while nothing got out, and closed the connection, then
/// nobody has it any more. Linux 5.15 says that it ended such a one and does nothing, and each kernel gives it up without a
/// word after a while. So whoever was not given an answer is told by us too, and so is whoever was not heard, as their
/// connection may not have been made here yet. Hearing it twice does no harm.
pub fn say_goodbye(ssh: &str) -> Result<usize> {
    let friend = match ssh.split_whitespace().collect::<Vec<_>>()[..] {
        [address, _, _, port] => address.split('%').next().and_then(|at| at.parse().ok()).zip(port.parse().ok()),
        _ => None,
    };
    let friend = friend.map(|(address, port): (IpAddr, u16)| (port, address.to_canonical()));
    // In a container the same port is another one outside, which the fence does not let through.
    let own = fs::metadata("/proc/self/ns/net")?.ino();
    let unsaid: Arc<Vec<Unsaid>> = Arc::new(fence::unsaid()?.iter().flatten().collect());
    // Each container has its own part of the network, which the processes in it know.
    let mut worlds = HashMap::new();
    for process in fs::read_dir("/proc")?.flatten() {
        let Ok(world) = File::open(process.path().join("ns/net")) else { continue };
        if let Ok(about) = world.metadata() {
            worlds.entry(about.ino()).or_insert(world);
        }
    }
    let ended = worlds.into_iter().map(|(number, world)| {
        let (friend, unsaid) = (friend.filter(|_| number == own), Arc::clone(&unsaid));
        // In a thread of its own, as that stays there.
        thread::spawn(move || {
            // SAFETY: this changes only which network this thread sees.
            if unsafe { libc::setns(world.as_raw_fd(), libc::CLONE_NEWNET) } < 0 {
                return 0;
            }
            let ended =
                [libc::AF_INET, libc::AF_INET6].iter().filter_map(|family| end_all(*family as u8, friend).ok()).sum();
            end_unsaid(&unsaid);
            ended
        })
    });
    Ok(ended.collect::<Vec<_>>().into_iter().map(|thread| thread.join().unwrap_or(0)).sum())
}

/// Ends all connections of one kind that this thread's network has with others, but those of the friend with that port here.
fn end_all(family: u8, friend: Option<(u16, IpAddr)>) -> Result<usize> {
    const BY_FAMILY: u16 = 20;
    const DESTROY: u16 = 21;
    // By the kernel's numbers of a connection's states: all but those that wait for new ones or are over.
    const ALIVE: u32 = 1 << 1 | 1 << 2 | 1 << 4 | 1 << 5 | 1 << 8 | 1 << 9 | 1 << 11;
    let ask = |id: &[u8]| {
        let mut body = vec![family, libc::IPPROTO_TCP as u8, 0, 0];
        body.extend(ALIVE.to_ne_bytes());
        body.extend(id);
        body
    };
    let kernel = Netlink::open(libc::NETLINK_SOCK_DIAG)?;
    let mut ended = 0;
    for one in kernel.ask(BY_FAMILY, true, &ask(&[0; ID]))? {
        let Some(id) = one.get(4..4 + ID) else { continue };
        let Some((port, far)) = ends(family, id) else { continue };
        if far.is_loopback() || friend == Some((port, far)) {
            continue;
        }
        // It may have ended by itself meanwhile.
        ended += usize::from(kernel.ask(DESTROY, false, &ask(id)).is_ok());
    }
    Ok(ended)
}

/// Ends the connections of this thread's network on which something was said that did not get out.
fn end_unsaid(unsaid: &[Unsaid]) {
    let mut from = HashMap::new();
    for one in unsaid {
        let (own, far) = both(one);
        // An address that is not in this network cannot be spoken from, and is that of another one.
        let Some(socket) = from.entry(own).or_insert_with(|| raw(own).ok()) else { continue };
        for at in places(one) {
            let (packet, (to, size)) = (over(one, at), address(far));
            // SAFETY: the packet and the address live across the call, and the sizes are theirs.
            unsafe {
                libc::sendto(socket.as_raw_fd(), packet.as_ptr().cast(), packet.len(), 0, (&raw const to).cast(), size)
            };
        }
    }
}

/// Where in a connection the other side may be. If they said something, that told it. Else they are where it began that they
/// did not hear, or where it ends, if they had heard that and it was not known here yet. If they are in between, their
/// computer asks where that end belongs, and the new server answers that it is over.
fn places((_, [first, last, said, heard, spoke]): &Unsaid) -> Vec<u32> {
    let mut all = Vec::new();
    for (at, there) in [(heard, spoke), (first, said), (last, said)] {
        if *there != 0 && !all.contains(at) {
            all.push(*at);
        }
    }
    all
}

/// The addresses of both sides, this server's first.
fn both((who, _): &Unsaid) -> (IpAddr, IpAddr) {
    let side = |at: usize| {
        let mut bytes = [0; 16];
        for (to, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(&who[at..at + 4]) {
            *to = word.to_ne_bytes();
        }
        if who[9] == 4 { IpAddr::from([bytes[0], bytes[1], bytes[2], bytes[3]]) } else { IpAddr::from(bytes) }
    };
    (side(0), side(4))
}

/// A packet that ends a connection at this place of what was said in it.
fn over(one: &Unsaid, at: u32) -> Vec<u8> {
    const RESET: u8 = 4;
    let mut packet = one.0[8].to_ne_bytes().to_vec();
    packet.extend(at.to_be_bytes());
    packet.extend([0, 0, 0, 0, 5 << 4, RESET, 0, 0, 0, 0, 0, 0]);
    let mut summed = packet.clone();
    match both(one) {
        (IpAddr::V4(own), IpAddr::V4(far)) => summed.extend([own.octets(), far.octets()].concat()),
        (IpAddr::V6(own), IpAddr::V6(far)) => summed.extend([own.octets(), far.octets()].concat()),
        _ => {}
    }
    summed.extend([0, libc::IPPROTO_TCP as u8, 0, packet.len() as u8]);
    let sum = checksum(&summed);
    packet[16..18].copy_from_slice(&sum.to_be_bytes());
    packet
}

/// A socket that sends whole packets of TCP from this address.
fn raw(own: IpAddr) -> Result<OwnedFd> {
    let family = if own.is_ipv4() { libc::AF_INET } else { libc::AF_INET6 };
    // SAFETY: a plain call.
    let socket = unsafe { libc::socket(family, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::IPPROTO_TCP) };
    ensure!(socket >= 0, std::io::Error::last_os_error());
    // SAFETY: it was just opened, and nobody else has it.
    let socket = unsafe { OwnedFd::from_raw_fd(socket) };
    let (at, size) = address(own);
    // SAFETY: the address lives across the call, and the size is its own.
    let bound = unsafe { libc::bind(socket.as_raw_fd(), (&raw const at).cast(), size) };
    ensure!(bound == 0, std::io::Error::last_os_error());
    Ok(socket)
}

/// An address as the kernel takes it, and how long that is.
fn address(of: IpAddr) -> (libc::sockaddr_storage, libc::socklen_t) {
    // SAFETY: all zeros are a valid one of each kind.
    let mut all: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    let size = match of {
        IpAddr::V4(four) => {
            // SAFETY: there is room for each kind, and it is aligned for each.
            let to = unsafe { &mut *(&raw mut all).cast::<libc::sockaddr_in>() };
            to.sin_family = libc::AF_INET as u16;
            to.sin_addr.s_addr = u32::from_ne_bytes(four.octets());
            size_of::<libc::sockaddr_in>()
        }
        IpAddr::V6(six) => {
            // SAFETY: as above.
            let to = unsafe { &mut *(&raw mut all).cast::<libc::sockaddr_in6>() };
            to.sin6_family = libc::AF_INET6 as u16;
            to.sin6_addr.s6_addr = six.octets();
            size_of::<libc::sockaddr_in6>()
        }
    };
    (all, size as libc::socklen_t)
}

/// The size of what the kernel knows a connection by: both ports, both addresses, a card and a cookie.
const ID: usize = 48;

/// The port here, and the address there.
fn ends(family: u8, id: &[u8]) -> Option<(u16, IpAddr)> {
    let port = u16::from_be_bytes(*id.first_chunk()?);
    let address = id.get(20..)?;
    let address = if i32::from(family) == libc::AF_INET {
        IpAddr::V4(Ipv4Addr::from(*address.first_chunk::<4>()?))
    } else {
        IpAddr::from(*address.first_chunk::<16>()?).to_canonical()
    };
    Some((port, address))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn the_kernel_takes_the_way() {
        // SAFETY: a plain call.
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let mut programs = EbpfLoader::new().load(PROGRAMS).unwrap();
        for name in ["way_back", ON] {
            let program: &mut SchedClassifier = programs.program_mut(name).unwrap().try_into().unwrap();
            program.load().unwrap();
        }
    }

    #[test]
    fn a_connection_is_known_by_the_port_here_and_the_address_there() {
        let mut id = [0; ID];
        id[..4].copy_from_slice(&[0, 80, 0xc3, 0x50]);
        id[4..8].copy_from_slice(&[192, 0, 2, 10]);
        id[20..24].copy_from_slice(&[198, 51, 100, 7]);
        assert_eq!(ends(libc::AF_INET as u8, &id), Some((80, "198.51.100.7".parse().unwrap())));
        id[20..36].copy_from_slice(&"::ffff:198.51.100.7".parse::<std::net::Ipv6Addr>().unwrap().octets());
        assert_eq!(ends(libc::AF_INET6 as u8, &id), Some((80, "198.51.100.7".parse().unwrap())));
        assert_eq!(ends(libc::AF_INET as u8, &id[..8]), None);
    }

    #[test]
    fn a_connection_is_ended_where_the_other_side_is() {
        let word = |bytes: [u8; 4]| u32::from_ne_bytes(bytes);
        let mut who = [0; 10];
        (who[0], who[4], who[8], who[9]) =
            (word([198, 51, 100, 10]), word([192, 0, 2, 7]), word([0, 80, 0xc3, 0x50]), 4);
        let one = (who, [0xffff_fff0, 5, 1, 0, 0]);
        assert_eq!(both(&one), ("198.51.100.10".parse().unwrap(), "192.0.2.7".parse().unwrap()));
        assert_eq!(places(&one), [0xffff_fff0, 5]);
        // They had heard some of it. Or they said something, and were not answered.
        assert_eq!(places(&(who, [100, 300, 1, 200, 1])), [200, 100, 300]);
        assert_eq!(places(&(who, [0, 0, 0, 7, 1])), [7]);
        assert_eq!(places(&(who, [7, 7, 1, 7, 1])), [7]);
        let packet = over(&one, one.1[0]);
        assert_eq!(packet[..14], [0, 80, 0xc3, 0x50, 0xff, 0xff, 0xff, 0xf0, 0, 0, 0, 0, 0x50, 4]);
        // What was summed with its own sum in it gives nought, which is how a receiver checks it.
        let summed = [&packet[..], &[198, 51, 100, 10, 192, 0, 2, 7, 0, 6, 0, 20]].concat();
        assert_eq!((packet.len(), checksum(&summed)), (20, 0));

        (who[0], who[3], who[4], who[7], who[9]) =
            (word([0x20, 1, 0xd, 0xb8]), word([0, 0, 0, 1]), word([0x20, 1, 0xd, 0xb8]), word([0, 0, 0, 2]), 6);
        assert_eq!(both(&(who, [0; 5])), ("2001:db8::1".parse().unwrap(), "2001:db8::2".parse().unwrap()));
    }

    #[test]
    fn a_first_packet_is_made_whole_again() {
        // From a real one, with its options and a hello of 4 bytes, and with what a virtual card leaves instead of the sums.
        let right = "4500003c1c464000400640d8c0000201c000020ac35000500000000100000000a002faf000000000020405b40402080a\
                     00000001000000000103030a";
        let bytes = |hex: &str| -> Vec<u8> {
            (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect()
        };
        let mut kept = [0; 1 + WORDS];
        kept[0] = 15;
        for (to, word) in kept[1..].iter_mut().zip(bytes(right).as_chunks().0) {
            *to = u32::from_ne_bytes(*word);
        }
        kept[1] = u32::from_ne_bytes([0x45, 0, 0, 64]);
        kept[3] = u32::from_ne_bytes([64, 6, 0xab, 0xcd]);
        let packet = whole(&kept).unwrap();
        assert_eq!((packet.len(), &packet[2..4]), (60, &[0, 60][..]));
        // What was summed with its own sum in it gives nought, which is how a receiver checks it.
        assert_eq!(checksum(&packet[..20]), 0);
        let mut summed = packet[12..].to_vec();
        summed.extend([0, 6, 0, 40]);
        assert_eq!(checksum(&summed), 0);
        assert_eq!(packet[40..], bytes(right)[40..]);
        for wrong in [0, 9, 21, u32::MAX] {
            kept[0] = wrong;
            assert!(whole(&kept).is_none());
        }
    }

    #[test]
    fn the_card_is_read_from_a_route() {
        assert_eq!(leaves_by("203.0.113.1 dev road src 10.77.0.2 uid 0 \n    cache \n"), Some("road"));
        assert_eq!(leaves_by("203.0.113.1 via 10.3.244.1 dev ens3 src 10.3.245.3 uid 0"), Some("ens3"));
        assert_eq!(leaves_by("RTNETLINK answers: Network is unreachable"), None);
    }

    #[test]
    fn a_link_that_carries_the_tunnel_is_found() {
        // SAFETY: a plain call.
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let ip = |words: &str| Command::new("ip").args(words.split(' ')).output().unwrap().status.success();
        let to = IpAddr::from([192, 0, 2, 77]);
        let by = |link: &str, kind: &str| {
            let (made, name) = (ip(kind), link.to_owned());
            let up = made && ip(&format!("link set {name} up")) && ip(&format!("route add 192.0.2.77/32 dev {name}"));
            let (found, ends) = (carrier(to), tunnel::ends_of(&name));
            ip(&format!("link del {name}"));
            up.then_some((found, ends))
        };
        assert_eq!(carrier(to).unwrap(), None);
        // A machine may lack the one or the other.
        if let Some((found, ends)) = by("tdtest0", "link add tdtest0 type wireguard") {
            assert_eq!(found.unwrap().as_deref(), Some("tdtest0"));
            let (port, far) = ends.unwrap();
            assert!(port != 0 && far.is_empty());
        }
        if let Some((found, _)) = by("tdtest1", "tuntap add dev tdtest1 mode tun") {
            assert!(found.unwrap_err().to_string().contains("tdtest1, a tunnel that one of its programs"));
        }
    }

    #[test]
    fn the_far_end_of_a_link_is_known() {
        // SAFETY: a plain call.
        if unsafe { libc::geteuid() } != 0 || Path::new("/sys/class/net").join(tunnel::NAME).exists() {
            return;
        }
        let [mut end, _] = tunnel::pair().unwrap();
        end.card = "lo".into();
        let to = "192.0.2.77:30001".parse().unwrap();
        // A machine may lack WireGuard.
        if tunnel::listen(&end, 0, 0).is_err() {
            return;
        }
        let ends = tunnel::meet(&end, Some(to)).and_then(|()| tunnel::ends_of(tunnel::NAME));
        tunnel::remove().unwrap();
        let (port, far) = ends.unwrap();
        assert!(port != 0);
        assert_eq!(far, [to]);
    }

    #[test]
    fn the_tunnel_leads_to_an_address_of_ipv4() {
        let to = |to: &str| far(&End { to: to.into(), ..End::default() });
        assert_eq!(to("192.0.2.1:30001").unwrap(), "192.0.2.1:30001".parse().unwrap());
        assert!(to("[2001:db8::1]:30001").is_err() && to("").is_err());
    }
}

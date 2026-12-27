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
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use aya::maps::{Array, Map, MapData};
use aya::programs::SchedClassifier;
use aya::programs::tc::{self, NlOptions, TcAttach, TcAttachType, TcError};
use aya::{Ebpf, EbpfLoader, include_bytes_aligned};
use touchdown_wire::netlink::Netlink;
use touchdown_wire::tunnel::{self, End};

use crate::fence::{Friend, PINS};

static PROGRAMS: &[u8] = include_bytes_aligned!(concat!(env!("OUT_DIR"), "/touchdown-way-ebpf"));
const ON: &str = "way_on";
/// How many addresses the kernel's part has room for.
const MOST: usize = 8;

/// Where the tunnel leads. Looked up while names can still be, and by IPv4, as the visitors are too.
pub fn far(end: &End) -> Result<SocketAddr> {
    let all = end.to.to_socket_addrs().with_context(|| end.to.clone())?;
    all.into_iter().find(SocketAddr::is_ipv4).with_context(|| format!("{} has no address of IPv4", end.to))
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
    ensure!((1..=MOST).contains(&end.addresses.len()), "{} addresses, and from 1 to {MOST} will do", end.addresses.len());
    let mut own = [0u32; MOST];
    for (to, address) in own.iter_mut().zip(&end.addresses) {
        *to = u32::from_ne_bytes(address.octets());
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
        .override_global("OWN", &own, true)
        .map_pin_path("DECISION", Path::new(PINS).join("DECISION"))
        .map_pin_path("OPEN", Path::new(PINS).join("OPEN"))
        .map_pin_path("PASSED", Path::new(PINS).join("PASSED"))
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

/// Lets people through, now that the new server is open. Answers whether that one was met.
pub fn open(end: &End) -> Result<bool> {
    // Again, as it tries only every five seconds, and may have tried just before.
    tunnel::meet(end, Some(far(end)?)).context("meeting the new server")?;
    array::<u32>("OPEN")?.set(0, &1, 0)?;
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(8) {
        if tunnel::state()?.is_some_and(|state| state.met) {
            return Ok(true);
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(false)
}

/// How many came, and how many seconds ago the last one did.
pub fn visitors() -> Result<(u64, Option<u64>)> {
    let passed = array::<u64>("PASSED")?;
    let (number, last) = (passed.get(&0, 0)?, passed.get(&1, 0)?);
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: the time is written to where it says, which lives across the call.
    unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &raw mut now) };
    let ago = (now.tv_sec as u64).saturating_sub(last / 1_000_000_000);
    Ok((number, (number > 0).then_some(ago)))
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
pub fn say_goodbye(ssh: &str) -> Result<usize> {
    let friend = match ssh.split_whitespace().collect::<Vec<_>>()[..] {
        [address, _, _, port] => address.split('%').next().and_then(|at| at.parse().ok()).zip(port.parse().ok()),
        _ => None,
    };
    let friend = friend.map(|(address, port): (IpAddr, u16)| (port, address.to_canonical()));
    // In a container the same port is another one outside, which the fence does not let through.
    let own = fs::metadata("/proc/self/ns/net")?.ino();
    // Each container has its own part of the network, which the processes in it know.
    let mut worlds = HashMap::new();
    for process in fs::read_dir("/proc")?.flatten() {
        let Ok(world) = File::open(process.path().join("ns/net")) else { continue };
        if let Ok(about) = world.metadata() {
            worlds.entry(about.ino()).or_insert(world);
        }
    }
    let ended = worlds.into_iter().map(|(number, world)| {
        let friend = friend.filter(|_| number == own);
        // In a thread of its own, as that stays there.
        thread::spawn(move || {
            // SAFETY: this changes only which network this thread sees.
            if unsafe { libc::setns(world.as_raw_fd(), libc::CLONE_NEWNET) } < 0 {
                return 0;
            }
            [libc::AF_INET, libc::AF_INET6].iter().filter_map(|family| end_all(*family as u8, friend).ok()).sum()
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
    fn the_tunnel_leads_to_an_address_of_ipv4() {
        let to = |to: &str| far(&End { to: to.into(), ..End::default() });
        assert_eq!(to("192.0.2.1:30001").unwrap(), "192.0.2.1:30001".parse().unwrap());
        assert!(to("[2001:db8::1]:30001").is_err() && to("").is_err());
    }
}

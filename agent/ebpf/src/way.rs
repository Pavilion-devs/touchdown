//! Passes on whoever still comes to a server that has moved.
//!
//! `way_on` sees all that arrives at the server's card, before anything else on it does, and leads it into the tunnel to
//! the new server, as it is. `way_back` sees what comes out of the tunnel, and has it leave by the card, as it is. So the
//! new server sees who asks, and they see the address that they asked.
//!
//! Both go by the decision that also puts the fence up for good (`fence.rs`), and do nothing before that. From then on
//! nothing for this server reaches its own programs or its firewall any more, but for what keeps it on its network, the
//! connection by which it is told what to do, and the tunnel itself.
#![no_std]
#![no_main]

use aya_ebpf::{
    Global,
    bindings::{TC_ACT_SHOT, TC_ACT_UNSPEC},
    btf_maps::{Array, HashMap},
    helpers::{bpf_ktime_get_boot_ns, bpf_redirect, bpf_redirect_neigh},
    macros::{btf_map, classifier},
    programs::TcContext,
};

/// As in `fence.rs`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Friend {
    pub address: [u8; 16],
    pub version: u16,
    pub port: u16,
}

const NOBODY: Friend = Friend { address: [0; 16], version: 0, port: 0 };
/// Who may still come to this server itself, by TCP and to this one port.
#[unsafe(no_mangle)]
static FRIEND: Global<Friend> = Global::new(NOBODY);
/// Where the tunnel leads, by UDP.
#[unsafe(no_mangle)]
static FAR: Global<Friend> = Global::new(NOBODY);
/// The kernel's numbers of the tunnel and of the card.
#[unsafe(no_mangle)]
static TUNNEL: Global<u32> = Global::new(0);
#[unsafe(no_mangle)]
static CARD: Global<u32> = Global::new(0);
/// This server's addresses, as they are in a packet.
#[unsafe(no_mangle)]
static OWN: Global<[u32; 8]> = Global::new([0; 8]);

/// The fence's own map.
#[btf_map]
static DECISION: HashMap<u32, u32, 1> = HashMap::new();
const COMMITTED: u32 = 1;
/// Anything but nought once the new server lets the tunnel in. Until then nothing goes there: WireGuard would answer that
/// the server cannot be reached, and that ends a visitor's try, who would else come again in a second.
#[btf_map]
static OPEN: Array<u32, 1> = Array::new();
/// How many connections were passed on, and when the last one was, in nanoseconds since the server's start.
#[btf_map]
static PASSED: Array<u64, 2> = Array::new();

const ETHERNET: usize = 14;
const IPV4: u16 = 0x0800;
const ICMP: u8 = 1;
const TCP: u8 = 6;
const UDP: u8 = 17;

#[classifier]
pub fn way_on(ctx: TcContext) -> i32 {
    // What is not passed on goes its way, up to the fence.
    if !committed() || OPEN.get_ptr(0).is_none_or(|open| unsafe { core::ptr::read_volatile(open) } == 0) {
        return TC_ACT_UNSPEC;
    }
    match goes_on(&ctx) {
        // SAFETY: plain numbers.
        Some(true) => unsafe { bpf_redirect(TUNNEL.load(), 0) as i32 },
        _ => TC_ACT_UNSPEC,
    }
}

#[classifier]
pub fn way_back(ctx: TcContext) -> i32 {
    // The tunnel's packets have no Ethernet header.
    let from: Option<u32> = ctx.load(12).ok();
    if !committed() || !from.is_some_and(own) || ctx.change_head(ETHERNET as u32, 0).is_err() {
        return TC_ACT_SHOT as i32;
    }
    if ctx.store(12, &IPV4.to_be(), 0).is_err() {
        return TC_ACT_SHOT as i32;
    }
    // SAFETY: with no next hop given, the kernel finds it, and fills in the header.
    unsafe { bpf_redirect_neigh(CARD.load(), core::ptr::null_mut(), 0, 0) as i32 }
}

#[inline(always)]
fn committed() -> bool {
    // Not `&0`. The compiler kept that nought in the same place as `TUNNEL`, which is nought until the agent changes it, and
    // then nobody was ever passed on.
    let only = 0;
    // SAFETY: the map gave the place, which others may write to meanwhile.
    DECISION.get_ptr(&only).is_some_and(|decision| unsafe { core::ptr::read_volatile(decision) } == COMMITTED)
}

#[inline(always)]
fn own(address: u32) -> bool {
    let all = OWN.load();
    let mut found = false;
    let mut at = 0;
    while at < all.len() {
        found |= all[at] != 0 && all[at] == address;
        at += 1;
    }
    found
}

/// Whether a packet that arrived at the card is for the new server. None when it is too short to tell.
#[inline(always)]
fn goes_on(ctx: &TcContext) -> Option<bool> {
    if u16::from_be(ctx.load(12).ok()?) != IPV4 || !own(ctx.load(ETHERNET + 16).ok()?) {
        return Some(false);
    }
    let first: u8 = ctx.load(ETHERNET).ok()?;
    let ports_at = ETHERNET + usize::from(first & 15) * 4;
    let protocol: u8 = ctx.load(ETHERNET + 9).ok()?;
    let from: [u8; 4] = ctx.load(ETHERNET + 12).ok()?;
    let is = |who: &Friend| who.version == 4 && from == [who.address[0], who.address[1], who.address[2], who.address[3]];
    let (friend, far) = (FRIEND.load(), FAR.load());
    // The later parts of a packet that was cut do not say which port they are for.
    if u16::from_be(ctx.load(ETHERNET + 6).ok()?) & 0x1fff != 0 {
        return Some(!(protocol == UDP && is(&far)));
    }
    if protocol == ICMP {
        // It may be about a connection that this server still has.
        return Some(!is(&friend) && !is(&far));
    }
    if protocol != TCP && protocol != UDP {
        return Some(true);
    }
    let ports: [u8; 4] = ctx.load(ports_at).ok()?;
    let (source, target) = (u16::from_be_bytes([ports[0], ports[1]]), u16::from_be_bytes([ports[2], ports[3]]));
    if protocol == UDP {
        const DHCP: u16 = 68;
        return Some(target != DHCP && !(is(&far) && source == far.port));
    }
    if is(&friend) && target == friend.port {
        return Some(false);
    }
    const SYN_AND_ACK: u8 = 0x12;
    const SYN: u8 = 0x02;
    if ctx.load::<u8>(ports_at + 13).ok()? & SYN_AND_ACK == SYN {
        count();
    }
    Some(true)
}

/// Two processors may count two connections as one, which is as good for knowing whether people still come.
#[inline(always)]
fn count() {
    if let (Some(number), Some(last)) = (PASSED.get_ptr_mut(0), PASSED.get_ptr_mut(1)) {
        // SAFETY: the map gave both places.
        unsafe {
            core::ptr::write_volatile(number, core::ptr::read_volatile(number) + 1);
            core::ptr::write_volatile(last, bpf_ktime_get_boot_ns());
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[unsafe(link_section = "license")]
#[unsafe(no_mangle)]
static LICENSE: [u8; 4] = *b"GPL\0";

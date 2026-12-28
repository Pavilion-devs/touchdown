//! Passes on whoever still comes to a server that has moved.
//!
//! `way_on` sees all that arrives at the server's card, before anything else on it does, and leads it into the tunnel to
//! the new server, as it is. `way_back` sees what comes out of the tunnel, and has it leave by the card, as it is. So the
//! new server sees who asks, and they see the address that they asked.
//!
//! Both go by the decision that also puts the fence up for good (`fence.rs`), and do nothing before that. From then on
//! nothing for this server reaches its own programs or its firewall any more, but for what keeps it on its network, the
//! connection by which it is told what to do, the tunnel itself, and the WireGuard link that carries it, if there is one.
//!
//! While the server is held, `way_on` notes who knocks. Their system would knock again after 1, 3, 7 and 15 seconds, so
//! somebody who comes 5 seconds before the new server opens could wait for 2 more, and in a longer pause for 16. So the
//! agent knocks for them as soon as it is open.
#![no_std]
#![no_main]

use aya_ebpf::{
    Global,
    bindings::{TC_ACT_SHOT, TC_ACT_UNSPEC},
    btf_maps::{Array, HashMap, LruHashMap},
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
/// The UDP port of a link of this server's own by which it reaches Virtax, or nought. The tunnel leads through that one.
#[unsafe(no_mangle)]
static CARRIER: Global<u16> = Global::new(0);
/// Where that link leads. It may be made anew while this server passes people on, and then has another port, but not these.
#[unsafe(no_mangle)]
static HOPS: Global<[Friend; 4]> = Global::new([NOBODY; 4]);
/// This server's addresses, as they are in a packet.
#[unsafe(no_mangle)]
static OWN: Global<[u32; 8]> = Global::new([0; 8]);

/// The fence's own map.
#[btf_map]
static DECISION: HashMap<u32, u32, 1> = HashMap::new();
const UNDECIDED: u32 = 0;
const COMMITTED: u32 = 1;
/// The fence's own, too: anything but nought while nobody gets in.
#[btf_map]
static RAISED: Array<u32, 1> = Array::new();
/// The first packet of each connection that somebody tried to make meanwhile: how many words of 4 bytes it has, and those.
/// By who sent it, to which address, and both ports. When there is no more room, the others knock again by themselves.
#[btf_map]
static KNOCKS: HashMap<[u32; 3], [u32; 1 + MOST], 4096> = HashMap::new();
/// The longest that both headers can be, without options of IP, which nobody uses.
const MOST: usize = 20;
/// Anything but nought once the new server lets the tunnel in. Until then nothing goes there: WireGuard would answer that
/// the server cannot be reached, and that ends a visitor's try, who would else come again in a second.
#[btf_map]
static OPEN: Array<u32, 1> = Array::new();
/// How many connections were passed on, and when the last one was, in nanoseconds since the server's start.
#[btf_map]
static PASSED: Array<u64, 2> = Array::new();
/// The same for each address that they came from. When there is no more room, who has not come for the longest is forgotten.
#[btf_map]
static COMERS: LruHashMap<u32, [u64; 2], 1024> = LruHashMap::new();

/// Whether there is an entry or not.
const ANY: u64 = 0;

const ETHERNET: usize = 14;
const IPV4: u16 = 0x0800;
const ICMP: u8 = 1;
const TCP: u8 = 6;
const UDP: u8 = 17;

#[classifier]
pub fn way_on(ctx: TcContext) -> i32 {
    // SAFETY: the maps gave the places, which others may write to meanwhile.
    let set = |map: &Array<u32, 1>| map.get_ptr(0).is_some_and(|it| unsafe { core::ptr::read_volatile(it) } != 0);
    let decision = decision();
    let open = decision == COMMITTED && set(&OPEN);
    // As the fence has it. What is not passed on goes its way, up to there.
    if decision != COMMITTED && (decision != UNDECIDED || !set(&RAISED)) {
        return TC_ACT_UNSPEC;
    }
    let Some((true, first)) = goes_on(&ctx) else { return TC_ACT_UNSPEC };
    if !open {
        if first {
            let _ = knock(&ctx);
        }
        return TC_ACT_UNSPEC;
    }
    if let (true, Ok(from)) = (first, ctx.load(ETHERNET + 12)) {
        count(from);
    }
    // SAFETY: plain numbers.
    unsafe { bpf_redirect(TUNNEL.load(), 0) as i32 }
}

/// Keeps the first packet of a connection. None if it is an unusual one.
#[inline(always)]
fn knock(ctx: &TcContext) -> Option<()> {
    const IPV4_WITHOUT_OPTIONS: u8 = 0x45;
    const SMALLEST: usize = 10;
    if ctx.load::<u8>(ETHERNET).ok()? != IPV4_WITHOUT_OPTIONS {
        return None;
    }
    let start: [u32; SMALLEST] = ctx.load(ETHERNET).ok()?;
    let words = 5 + usize::from(ctx.load::<u8>(ETHERNET + 20 + 12).ok()? >> 4);
    let mut kept = [0; 1 + MOST];
    kept[0] = words as u32;
    let mut at = 0;
    while at < MOST {
        if at < SMALLEST {
            kept[1 + at] = start[at];
        } else if at < words {
            kept[1 + at] = ctx.load(ETHERNET + at * 4).ok()?;
        }
        at += 1;
    }
    const NEW: u64 = 1;
    let who = [start[3], start[4], start[5]];
    if KNOCKS.insert(&who, &kept, NEW).is_ok() {
        // The agent sends it past this program.
        count(who[0]);
        return Some(());
    }
    KNOCKS.insert(&who, &kept, ANY).ok()
}

#[classifier]
pub fn way_back(ctx: TcContext) -> i32 {
    // The tunnel's packets have no Ethernet header.
    let from: Option<u32> = ctx.load(12).ok();
    if decision() != COMMITTED || !from.is_some_and(own) || ctx.change_head(ETHERNET as u32, 0).is_err() {
        return TC_ACT_SHOT as i32;
    }
    if ctx.store(12, &IPV4.to_be(), 0).is_err() {
        return TC_ACT_SHOT as i32;
    }
    // SAFETY: with no next hop given, the kernel finds it, and fills in the header.
    unsafe { bpf_redirect_neigh(CARD.load(), core::ptr::null_mut(), 0, 0) as i32 }
}

#[inline(always)]
fn decision() -> u32 {
    // Not `&0`. The compiler kept that nought in the same place as `TUNNEL`, which is nought until the agent changes it, and
    // then nobody was ever passed on.
    let only = 0;
    // SAFETY: the map gave the place, which others may write to meanwhile.
    DECISION.get_ptr(&only).map_or(UNDECIDED, |decision| unsafe { core::ptr::read_volatile(decision) })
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

/// Whether a packet that arrived at the card is for the new server, and whether it is the first of a connection. None when
/// it is too short to tell.
#[inline(always)]
fn goes_on(ctx: &TcContext) -> Option<(bool, bool)> {
    if u16::from_be(ctx.load(12).ok()?) != IPV4 || !own(ctx.load(ETHERNET + 16).ok()?) {
        return None;
    }
    let first: u8 = ctx.load(ETHERNET).ok()?;
    let ports_at = ETHERNET + usize::from(first & 15) * 4;
    let protocol: u8 = ctx.load(ETHERNET + 9).ok()?;
    let from: [u8; 4] = ctx.load(ETHERNET + 12).ok()?;
    let is =
        |who: &Friend| who.version == 4 && from == [who.address[0], who.address[1], who.address[2], who.address[3]];
    let (friend, far, hops) = (FRIEND.load(), FAR.load(), HOPS.load());
    // The later parts of a packet that was cut do not say which port they are for.
    if u16::from_be(ctx.load(ETHERNET + 6).ok()?) & 0x1fff != 0 {
        return Some((!(protocol == UDP && (is(&far) || hops.iter().any(is))), false));
    }
    if protocol == ICMP {
        // It may be about a connection that this server still has.
        return Some((!is(&friend) && !is(&far) && !hops.iter().any(is), false));
    }
    if protocol != TCP && protocol != UDP {
        return Some((true, false));
    }
    let ports: [u8; 4] = ctx.load(ports_at).ok()?;
    let (source, target) = (u16::from_be_bytes([ports[0], ports[1]]), u16::from_be_bytes([ports[2], ports[3]]));
    if protocol == UDP {
        const DHCP: u16 = 68;
        let from = |who: &Friend| is(who) && source == who.port;
        let kept = target == DHCP || target == CARRIER.load() || from(&far) || hops.iter().any(from);
        return Some((!kept, false));
    }
    const SYN_AND_ACK: u8 = 0x12;
    const SYN: u8 = 0x02;
    let first = ctx.load::<u8>(ports_at + 13).ok()? & SYN_AND_ACK == SYN;
    Some((!(is(&friend) && target == friend.port), first))
}

/// Two processors may count two connections as one, which is as good for knowing whether people still come.
#[inline(always)]
fn count(from: u32) {
    // SAFETY: a plain question to the kernel.
    let now = unsafe { bpf_ktime_get_boot_ns() };
    let more = |number: *mut u64, last: *mut u64| {
        // SAFETY: a map gave both places.
        unsafe {
            core::ptr::write_volatile(number, core::ptr::read_volatile(number) + 1);
            core::ptr::write_volatile(last, now);
        }
    };
    if let (Some(number), Some(last)) = (PASSED.get_ptr_mut(0), PASSED.get_ptr_mut(1)) {
        more(number, last);
    }
    match COMERS.get_ptr_mut(&from) {
        // SAFETY: the map gave the place, which has both.
        Some(theirs) => unsafe { more(&raw mut (*theirs)[0], &raw mut (*theirs)[1]) },
        None => {
            let _ = COMERS.insert(&from, &[1, now], ANY);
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

//! Keeps a server that has moved away from everyone it served.
//!
//! These two programs see every packet that goes into or out of a socket on the server, also those of its containers.
//! They let all pass until `RAISED` is set, which is one write to memory. So the fence is in place and proven before it
//! is needed, and neither raising nor lowering it needs the disk, which stands still in between, or another program.
//!
//! What still passes a raised fence is what has nobody to serve: the server's talk with itself, the messages that keep
//! it on its network, the connection by which it is told what to do, the one that takes its last blocks away, and the
//! tunnel to the new server.
//!
//! Whoever was answered after that never hears it, and must not. And whoever says something is not heard. `UNSAID` has the
//! place in each such connection, so that the agent can say that it is over once the server has moved.
#![no_std]
#![no_main]

use core::ptr::NonNull;

use aya_ebpf::{
    EbpfContext, Global,
    bindings::__sk_buff,
    btf_maps::{Array, HashMap},
    macros::{btf_map, cgroup_skb},
    programs::SkBuffContext,
};

/// Someone far away. An IPv4 address is in the first four bytes.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Friend {
    pub address: [u8; 16],
    pub version: u16,
    pub port: u16,
}

const NOBODY: Friend = Friend { address: [0; 16], version: 0, port: 0 };
/// Who may still come, by TCP and to this one port of the server.
#[unsafe(no_mangle)]
static FRIEND: Global<Friend> = Global::new(NOBODY);
/// Where the server may still go, by TCP and to this one port over there: by IPv4, and by IPv6.
#[unsafe(no_mangle)]
static RECEIVER: Global<[Friend; 2]> = Global::new([NOBODY; 2]);
/// Where the tunnel to the new server leads, by UDP.
#[unsafe(no_mangle)]
static FAR: Global<Friend> = Global::new(NOBODY);

/// Anything but nought while the fence is up.
#[btf_map]
static RAISED: Array<u32, 1> = Array::new();
/// Packets seen on their way in and on their way out, for the agent to see that there is no way around.
#[btf_map]
static SEEN: Array<u64, 2> = Array::new();
/// How the landing ended. The kernel lets one entry in, and whoever writes it first has decided. From then on it does not
/// matter what `RAISED` says: the fence is up for good, or it is open.
#[btf_map]
static DECISION: HashMap<u32, u32, 1> = HashMap::new();
const COMMITTED: u32 = 1;
const UNDECIDED: u32 = 0;
/// What the server still said to others when nothing got out any more, by connection: where in it that begins and where it
/// ends, and 1 if there is any. So the agent can end each at the very place where the other is. Of those who said something
/// themselves it has how much they had heard, and 1. They may think that they are connected while this server does not yet know of it: it has said hello,
/// and what they answered came too late. Then nobody but us can tell them, and they would ask again after 3, 7 and 14 seconds.
/// By both addresses, that of the server first, both ports, and the version of IP. All but the version and the values are as
/// in a packet. When there is no more room, the others are left to the kernel.
#[btf_map]
static UNSAID: HashMap<[u32; 10], [u32; 5], 16384> = HashMap::new();

const PASS: i32 = 1;
const DROP: i32 = 0;

#[cgroup_skb(ingress)]
pub fn fence_in(ctx: SkBuffContext) -> i32 {
    verdict(&ctx, true)
}

#[cgroup_skb(egress)]
pub fn fence_out(ctx: SkBuffContext) -> i32 {
    verdict(&ctx, false)
}

#[inline(always)]
fn verdict(ctx: &SkBuffContext, inward: bool) -> i32 {
    if let Some(seen) = SEEN.get_ptr_mut(u32::from(!inward)) {
        // SAFETY: the map gave the place. Two processors may count one packet for two, and it only matters whether it is
        // nought.
        unsafe { core::ptr::write_volatile(seen, core::ptr::read_volatile(seen) + 1) };
    }
    // SAFETY: as above, for reading.
    // Not `&0`. The compiler may keep that nought in the same place as a setting that is nought until the agent changes it.
    let only = 0;
    let decision = DECISION.get_ptr(&only).map_or(UNDECIDED, |decision| unsafe { core::ptr::read_volatile(decision) });
    let raised = RAISED.get_ptr(0).is_none_or(|raised| unsafe { core::ptr::read_volatile(raised) } != 0);
    let up = decision == COMMITTED || (decision == UNDECIDED && raised);
    // SAFETY: the kernel gave the packet.
    let packet = unsafe { NonNull::new_unchecked(ctx.as_ptr().cast()) };
    if !up || passes(packet, inward, decision == COMMITTED).unwrap_or(false) {
        return PASS;
    }
    let _ = note(packet, inward);
    DROP
}

/// Keeps where in a connection something was said that does not get through. None if it is not part of one.
/// This and `passes` are called, as the kernel gives a program 512 bytes for all that it keeps in a call, and both need many.
#[inline(never)]
fn note(packet: NonNull<__sk_buff>, inward: bool) -> Option<()> {
    let ctx = SkBuffContext::new(packet);
    const TCP: u8 = 6;
    const FIN: u8 = 1;
    const SYN: u8 = 2;
    const RST: u8 = 4;
    const ACK: u8 = 16;
    let first: u8 = ctx.load(0).ok()?;
    let mut who = [0; 10];
    let (protocol, ports_at) = if first >> 4 == 4 {
        [who[0], who[4]] = ctx.load(12).ok()?;
        who[9] = 4;
        (ctx.load::<u8>(9).ok()?, usize::from(first & 15) * 4)
    } else {
        [who[0], who[1], who[2], who[3], who[4], who[5], who[6], who[7]] = ctx.load(8).ok()?;
        who[9] = 6;
        (ctx.load::<u8>(6).ok()?, 40)
    };
    if protocol != TCP {
        return None;
    }
    let [ports, begins, heard]: [u32; 3] = ctx.load(ports_at).ok()?;
    let [words, flags]: [u8; 2] = ctx.load(ports_at + 12).ok()?;
    // Whoever only just knocks does so again, and would take an end for a refusal.
    if flags & SYN != 0 {
        return None;
    }
    let (begins, ends) = if inward {
        if flags & (RST | ACK) != ACK {
            return None;
        }
        // The server is first, also where it is the one that was spoken to.
        who = [who[4], who[5], who[6], who[7], who[0], who[1], who[2], who[3], ports.rotate_left(16), who[9]];
        (0, 0)
    } else {
        who[8] = ports;
        let headers = ports_at as u32 + u32::from(words >> 4) * 4;
        let begins = u32::from_be(begins);
        let ends = begins.wrapping_add(ctx.len().wrapping_sub(headers)).wrapping_add(u32::from(flags & FIN));
        // Nothing was said, as when one side asks whether the other is still there. That is also asked from another place.
        // The kernel ends such a connection by itself, as somebody still has it.
        if begins == ends {
            return None;
        }
        (begins, ends)
    };
    let heard = u32::from_be(heard);
    // These numbers start again from nought, so which one is earlier shows only in how far they are apart.
    let earlier = |a: u32, b: u32| (a.wrapping_sub(b) as i32) < 0;
    let kept = match UNSAID.get_ptr_mut(&who) {
        Some(kept) => kept,
        None => {
            const NEW: u64 = 1;
            let first = if inward { [0, 0, 0, heard, 1] } else { [begins, ends, 1, 0, 0] };
            if UNSAID.insert(&who, &first, NEW).is_ok() {
                return Some(());
            }
            // The other direction came at the same moment on another processor, and was first. Or there is no more room.
            UNSAID.get_ptr_mut(&who)?
        }
    };
    // Each direction has its own numbers, as both may come at once on two processors.
    // SAFETY: the map gave the place. If two write the same number at once, one of them counts, and it is said again soon.
    unsafe {
        let [first, last, said, theirs, spoke] = [0, 1, 2, 3, 4].map(|at| (&raw mut (*kept)[at]));
        let (read, write) =
            (|at: *mut u32| core::ptr::read_volatile(at), |at, value| core::ptr::write_volatile(at, value));
        if inward {
            // An older packet may come late, and they have heard no less since.
            if read(spoke) == 0 || earlier(read(theirs), heard) {
                write(theirs, heard);
            }
            write(spoke, 1);
        } else {
            let any = read(said) != 0;
            if !any || earlier(begins, read(first)) {
                write(first, begins);
            }
            if !any || earlier(read(last), ends) {
                write(last, ends);
            }
            write(said, 1);
        }
    }
    Some(())
}

/// Whether a packet has nothing to do with what the server did for others. None when it is too short to tell.
#[inline(never)]
fn passes(packet: NonNull<__sk_buff>, inward: bool, moved: bool) -> Option<bool> {
    let ctx = SkBuffContext::new(packet);
    const LOOPBACK: u32 = 1;
    // SAFETY: the kernel gave the packet, and lets this be read.
    if unsafe { (*packet.as_ptr()).ifindex } == LOOPBACK {
        return Some(true);
    }
    const TCP: u8 = 6;
    const UDP: u8 = 17;
    let first: u8 = ctx.load(0).ok()?;
    let version = first >> 4;
    let mut far = [0; 16];
    let (protocol, ports_at) = match version {
        4 => {
            let four: [u8; 4] = ctx.load(if inward { 12 } else { 16 }).ok()?;
            [far[0], far[1], far[2], far[3]] = four;
            (ctx.load::<u8>(9).ok()?, usize::from(first & 15) * 4)
        }
        6 => {
            far = ctx.load(if inward { 8 } else { 24 }).ok()?;
            (ctx.load::<u8>(6).ok()?, 40)
        }
        _ => return Some(false),
    };
    // Answers to pings, and on IPv6 also what finds the neighbours.
    if matches!((version, protocol), (4, 1) | (6, 58)) {
        return Some(true);
    }
    if protocol != TCP && protocol != UDP {
        return Some(false);
    }
    let ports: [u8; 4] = ctx.load(ports_at).ok()?;
    let (source, target) = (u16::from_be_bytes([ports[0], ports[1]]), u16::from_be_bytes([ports[2], ports[3]]));
    let (own, other) = if inward { (target, source) } else { (source, target) };
    let is = |who: &Friend| u16::from(version) == who.version && same(&far, &who.address);
    if protocol == UDP {
        let tunnel = FAR.load();
        // DHCP, so that it keeps its address and can still be reached by the friend.
        return Some(matches!((own, other), (68, 67) | (546, 547)) || (other == tunnel.port && is(&tunnel)));
    }
    // Once it has moved, it may tell those who still hold a connection that this is over, which carries nothing else.
    const RESET: u8 = 4;
    if moved && !inward && ctx.load::<u8>(ports_at + 13).ok()? & RESET != 0 {
        return Some(true);
    }
    let friend = FRIEND.load();
    let [four, six] = RECEIVER.load();
    let receiver = if version == 4 { four } else { six };
    Some((own == friend.port && is(&friend)) || (other == receiver.port && is(&receiver)))
}

/// Not `==`, for which the compiler may call a function that is not there.
#[inline(always)]
fn same(a: &[u8; 16], b: &[u8; 16]) -> bool {
    u128::from_ne_bytes(*a) == u128::from_ne_bytes(*b)
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[unsafe(link_section = "license")]
#[unsafe(no_mangle)]
static LICENSE: [u8; 4] = *b"GPL\0";

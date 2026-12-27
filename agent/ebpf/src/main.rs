//! Marks every part of a disk that is written, while the server that owns the disk keeps working.
//!
//! The disk is cut into chunks of 64 KiB, and each has one byte in `MARKS`, which the agent maps into its own memory.
//! A request marks its chunks twice: when it is handed to the disk and when the disk has done it. The agent clears a
//! mark and only then reads the chunk, so whichever way a write and a read fall together, a chunk whose copy may be
//! old has its mark set again.
//!
//! One byte and not one bit, because setting a byte needs no lock and cannot undo a neighbour's.
#![no_std]
#![no_main]
#![feature(core_intrinsics)]
#![allow(
    internal_features,
    reason = "the BPF target has no atomic types, and a count shared by every processor needs an atomic add"
)]

use core::intrinsics::{AtomicOrdering, atomic_xadd};

use aya_ebpf::{
    Global,
    bindings::BPF_F_MMAPABLE,
    btf_maps::Array,
    helpers::bpf_probe_read_kernel,
    macros::{btf_map, raw_tracepoint},
    programs::RawTracePointContext,
};

/// Sectors are 512 bytes in the block layer, whatever the disk itself uses, so a chunk of 64 KiB is 128 of them.
const CHUNK_SHIFT: u64 = 7;
/// Marks are kept a page to an entry. An array map rounds every entry up to 8 bytes, so with an entry for each mark
/// the marks would lie 8 bytes apart, and an agent that reads them side by side would miss seven of every eight.
pub const PAGE: u64 = 4096;
/// A request longer than this many chunks (8 MiB) is kept as a range instead, and so is every discard: one can cover the
/// whole disk.
const MOST_CHUNKS: u64 = 128;
/// How many ranges are kept between two readings. When more come, the agent sees it by their turns and copies everything.
const MOST_RANGES: u32 = 1 << 16;
/// How many places one discard can have. This is the most that a drive can take at once.
const MOST_PLACES: u32 = 256;

/// The disk that is tracked, by the number that the kernel keeps for it.
#[unsafe(no_mangle)]
static DEVICE: Global<u32> = Global::new(0);
/// How many chunks the disk has.
#[unsafe(no_mangle)]
static CHUNKS: Global<u64> = Global::new(0);
/// Where this kernel keeps what is read here. The agent takes it from the kernel's own description of its types.
#[unsafe(no_mangle)]
static PLACES: Global<[u32; 11]> = Global::new([0; 11]);
/// What the numbers in `PLACES` are, one after the other.
const REQUEST_QUEUE: usize = 0;
const REQUEST_FLAGS: usize = 1;
const REQUEST_LENGTH: usize = 2;
const REQUEST_SECTOR: usize = 3;
const QUEUE_DISK: usize = 4;
const DISK_MAJOR: usize = 5;
const DISK_MINOR: usize = 6;
const REQUEST_BIO: usize = 7;
const BIO_NEXT: usize = 8;
const BIO_SECTOR: usize = 9;
const BIO_SIZE: usize = 10;

/// The kernel has the kind of a request in the lowest byte of its flags. From `RAW` on they are a drive's own commands,
/// of which the odd ones send something to it.
const READ: u8 = 0;
const DISCARD: u8 = 3;
const SECURE_ERASE: u8 = 5;
const RAW: u8 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Range {
    pub sector: u64,
    pub sectors: u64,
    /// One more than the place this range has among all ranges ever kept, written last. The count in `Counts` goes up
    /// before the range is there, so the agent waits for the turn it expects, and copies everything if it sees a later
    /// one: then it has fallen a whole round behind.
    pub turn: u64,
}

/// Counted by the programs and read by the agent.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Counts {
    /// Requests marked when they were handed to the disk, and when the disk had done them, by each program that saw them.
    /// The agent writes to the disk itself before it starts, and expects to see both go up.
    pub issued: u64,
    pub completed: u64,
    /// Ranges added to `RANGES` since the start.
    pub ranges: u64,
    /// Requests that may have written anywhere, such as raw commands to the drive. The agent looks at everything again.
    pub raw: u64,
    /// The flags of the last of those, whose lowest byte is what kind of request it was.
    pub raw_flags: u64,
    /// Requests that could not be marked. Anything but nought means that the marks cannot be trusted.
    pub lost: u64,
}

/// The agent maps these into its own memory, so that reading them costs no call into the kernel.
const MAPPED: usize = BPF_F_MMAPABLE as usize;
/// One page for each 256 MiB of the disk. The agent makes it as long as the disk needs before it loads the programs.
#[btf_map]
static MARKS: Array<[u8; PAGE as usize], 1, MAPPED> = Array::new();
#[btf_map]
static RANGES: Array<Range, { MOST_RANGES as usize }, MAPPED> = Array::new();
#[btf_map]
static COUNTS: Array<Counts, 1, MAPPED> = Array::new();

/// Every program is there three times, because the kernel does not start one that is running on the same processor already:
/// one that an interrupt brings up in the middle of it is left out. On some machines a busy disk makes that happen several
/// times a second, and on others never. The kernel counts it, and the agent reports the count.
///
/// What runs on a processor can be interrupted by a soft interrupt, and that by a hard one, and each is inside one program
/// at a time. So when a request comes up, no more than two of the three are held up below it, and the third marks it. This
/// holds on every kernel that does not switch tasks inside a tracepoint, and Linux 5.15 to 6.8 do not. Linux 7.0 may. There
/// it would take three programs that were each stopped halfway on one processor, and the agent's audit is what is left.
///
/// They are raw tracepoints, as the kernel leaves out one on a plain tracepoint while any other such program runs, also
/// those of other tools, and then three of them are no better than one.
macro_rules! programs {
    ($($issued:ident $completed:ident)*) => {$(
        #[raw_tracepoint(tracepoint = "block_rq_issue")]
        pub fn $issued(ctx: RawTracePointContext) -> i32 {
            if let Some(counts) = mark(ctx.arg(0), None) {
                // SAFETY: the map gave the place.
                unsafe { add(&raw mut (*counts).issued) };
            }
            0
        }

        /// Runs before anyone who waits for the request hears that it is done.
        #[raw_tracepoint(tracepoint = "block_rq_complete")]
        pub fn $completed(ctx: RawTracePointContext) -> i32 {
            // A disk may do a request in parts, and the third argument is how many bytes of it are done now.
            if let Some(counts) = mark(ctx.arg(0), Some(ctx.arg(2))) {
                // SAFETY: the map gave the place.
                unsafe { add(&raw mut (*counts).completed) };
            }
            0
        }
    )*};
}
programs! {
    issued_1 completed_1
    issued_2 completed_2
    issued_3 completed_3
}

/// Reads a field of one of the kernel's own structs.
#[inline(always)]
fn field<T>(of: *const u8, place: u32) -> Option<T> {
    // SAFETY: the kernel checks the address, and a wrong one only fails.
    unsafe { bpf_probe_read_kernel(of.wrapping_add(place as usize).cast::<T>()) }.ok()
}

/// Marks what a request writes, and answers where to count it.
#[inline(always)]
fn mark(request: *const u8, length: Option<u32>) -> Option<*mut Counts> {
    let places = PLACES.load();
    let queue = field::<*const u8>(request, places[REQUEST_QUEUE]);
    let Some(disk) = queue.and_then(|queue| field::<*const u8>(queue, places[QUEUE_DISK])) else {
        return lost();
    };
    if disk.is_null() {
        return None;
    }
    let (Some(major), Some(minor)) = (field::<u32>(disk, places[DISK_MAJOR]), field::<u32>(disk, places[DISK_MINOR]))
    else {
        return lost();
    };
    if major << 20 | minor != DEVICE.load() {
        return None;
    }
    let flags = field::<u32>(request, places[REQUEST_FLAGS]);
    let (Some(flags), Some(sector)) = (flags, field::<u64>(request, places[REQUEST_SECTOR])) else {
        return lost();
    };
    let Some(length) = length.or_else(|| field::<u32>(request, places[REQUEST_LENGTH])) else {
        return lost();
    };
    // Only a plain read leaves the disk as it was. Everything else is marked: writes, discards, blank writes, and
    // whatever a newer kernel adds.
    let kind = flags as u8;
    if kind == READ {
        return None;
    }
    let counts = COUNTS.get_ptr_mut(0)?;
    if kind >= RAW {
        // One without data may do anything too, such as an NVMe command to blank a part of the drive.
        if kind & 1 == 1 || length == 0 {
            // SAFETY: the map gave the place.
            unsafe {
                core::ptr::write_volatile(&raw mut (*counts).raw_flags, u64::from(flags));
                add(&raw mut (*counts).raw);
            }
        }
        return None;
    }
    if kind == DISCARD || kind == SECURE_ERASE {
        return keep_discard(counts, request, &places);
    }
    // A flush carries nothing.
    let sectors = u64::from(length) >> 9;
    if sectors == 0 {
        return None;
    }
    let Some(end) = sector.checked_add(sectors - 1) else {
        return lost();
    };
    let first = sector >> CHUNK_SHIFT;
    let last = end >> CHUNK_SHIFT;
    if last >= CHUNKS.load() {
        return lost();
    }
    if last - first >= MOST_CHUNKS {
        keep_range(counts, sector, sectors);
    } else {
        for at in 0..MOST_CHUNKS {
            // Hidden from the compiler, which would otherwise count chunks and not steps, and the verifier could no
            // longer tell that the loop ends.
            let chunk = first + core::hint::black_box(at);
            if chunk > last {
                break;
            }
            let Some(page) = MARKS.get_ptr_mut((chunk / PAGE) as u32) else {
                return lost();
            };
            // SAFETY: the map gave the page, and the rest of a division by its size is inside it.
            unsafe { core::ptr::write_volatile(page.cast::<u8>().add((chunk % PAGE) as usize), 1) };
        }
    }
    Some(counts)
}

/// The kernel puts discards of places far apart into one request, which then has the sector of the first and the length of
/// all. So each is taken from the list that the request was made of.
#[inline(always)]
fn keep_discard(counts: *mut Counts, request: *const u8, places: &[u32; 11]) -> Option<*mut Counts> {
    let Some(mut bio) = field::<*const u8>(request, places[REQUEST_BIO]) else {
        return lost();
    };
    for _ in 0..MOST_PLACES {
        if bio.is_null() {
            return Some(counts);
        }
        let place = (field::<u64>(bio, places[BIO_SECTOR]), field::<u32>(bio, places[BIO_SIZE]));
        let (Some(sector), Some(size), Some(next)) = (place.0, place.1, field::<*const u8>(bio, places[BIO_NEXT]))
        else {
            return lost();
        };
        if size >> 9 != 0 {
            keep_range(counts, sector, u64::from(size) >> 9);
        }
        bio = next;
    }
    if !bio.is_null() {
        // More than there can be, so the agent has to look at everything.
        // SAFETY: the map gave the place.
        unsafe { add(&raw mut (*counts).raw) };
    }
    Some(counts)
}

#[inline(always)]
fn keep_range(counts: *mut Counts, sector: u64, sectors: u64) {
    // SAFETY: the map gave the place.
    let at = unsafe { add(&raw mut (*counts).ranges) };
    let Some(range) = RANGES.get_ptr_mut((at % u64::from(MOST_RANGES)) as u32) else {
        lost();
        return;
    };
    // SAFETY: as above. Three writes in this order, which the compiler keeps because they are volatile.
    unsafe {
        core::ptr::write_volatile(&raw mut (*range).sector, sector);
        core::ptr::write_volatile(&raw mut (*range).sectors, sectors);
        core::ptr::write_volatile(&raw mut (*range).turn, at + 1);
    }
}

#[inline(always)]
fn lost() -> Option<*mut Counts> {
    let counts = COUNTS.get_ptr_mut(0)?;
    // SAFETY: the map gave the place.
    unsafe { add(&raw mut (*counts).lost) };
    None
}

/// Adds one, and answers what was there before, which needs BPF v3 (Linux 5.12). Not `Relaxed`: for that the compiler
/// picks the instruction that does not answer, and what comes back is the one that was added.
#[inline(always)]
unsafe fn add(to: *mut u64) -> u64 {
    // SAFETY: the caller gives a place inside a map, aligned as a u64.
    unsafe { atomic_xadd::<u64, u64, { AtomicOrdering::AcqRel }>(to, 1) }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

#[unsafe(link_section = "license")]
#[unsafe(no_mangle)]
static LICENSE: [u8; 4] = *b"GPL\0";

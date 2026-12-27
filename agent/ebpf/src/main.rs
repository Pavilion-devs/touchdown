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
    macros::{btf_map, tracepoint},
    programs::TracePointContext,
};

/// Sectors are 512 bytes in the block layer, whatever the disk itself uses, so a chunk of 64 KiB is 128 of them.
const CHUNK_SHIFT: u64 = 7;
/// Marks are kept a page to an entry. An array map rounds every entry up to 8 bytes, so with an entry for each mark
/// the marks would lie 8 bytes apart, and an agent that reads them side by side would miss seven of every eight.
pub const PAGE: u64 = 4096;
/// A request longer than this many chunks (8 MiB) is kept as a range instead: a discard can cover the whole disk.
const MOST_CHUNKS: u64 = 128;
/// How many ranges are kept between two readings. When more come, the agent sees it by their turns and copies everything.
const MOST_RANGES: u32 = 4096;

/// The disk that is tracked, as the kernel numbers it: the whole disk, as requests to its partitions carry its number.
#[unsafe(no_mangle)]
static DEVICE: Global<u32> = Global::new(0);
/// How many chunks the disk has.
#[unsafe(no_mangle)]
static CHUNKS: Global<u64> = Global::new(0);
/// How far past `LETTERS` the kernel puts the letters that say what a request does. It differs between kernels and between the two
/// tracepoints, so the agent reads both from the kernel's own description of them.
#[unsafe(no_mangle)]
static LETTERS_AT_ISSUE: Global<u32> = Global::new(0);
#[unsafe(no_mangle)]
static LETTERS_AT_COMPLETE: Global<u32> = Global::new(0);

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
    /// Requests that were marked. The agent writes to the disk itself before it starts, and expects to see it here.
    pub marked: u64,
    /// Ranges added to `RANGES` since the start.
    pub ranges: u64,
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

#[tracepoint(category = "block", name = "block_rq_issue")]
pub fn issued(ctx: TracePointContext) -> u32 {
    mark(&ctx, LETTERS_AT_ISSUE.load());
    0
}

#[tracepoint(category = "block", name = "block_rq_complete")]
pub fn completed(ctx: TracePointContext) -> u32 {
    mark(&ctx, LETTERS_AT_COMPLETE.load());
    0
}

/// Both tracepoints start with the same three fields, at these places, on every kernel since 2.6.
const DEV: usize = 8;
const SECTOR: usize = 16;
const SECTORS: usize = 24;
/// The letters start here, or two bytes on where the kernel also says the request's priority.
const LETTERS: usize = 32;

#[inline(always)]
fn mark(ctx: &TracePointContext, letters: u32) {
    // SAFETY: the three fields are inside the record of both tracepoints, and are read through the kernel's own copy.
    let (Ok(dev), Ok(sector), Ok(sectors)) = (unsafe {
        (
            ctx.read_at::<u32>(DEV),
            ctx.read_at::<u64>(SECTOR),
            ctx.read_at::<u32>(SECTORS),
        )
    }) else {
        return lost();
    };
    // A flush carries no sectors, and a request that is not for a place on the disk carries sector -1.
    if dev != DEVICE.load() || sectors == 0 || sector == u64::MAX {
        return;
    }
    // Only a plain read leaves the disk as it was. Everything else is marked: writes, discards, blank writes, and
    // whatever a newer kernel adds. The letters are at 32 or 34, and the verifier wants a fixed place to read from.
    // SAFETY: both tracepoints have at least 8 more bytes there.
    match unsafe { ctx.read_at::<u64>(LETTERS) } {
        Ok(eight) if (eight >> ((letters & 7) * 8)) as u8 == b'R' => return,
        Ok(_) => {}
        Err(_) => return lost(),
    }

    let sectors = u64::from(sectors);
    let Some(end) = sector.checked_add(sectors - 1) else {
        return lost();
    };
    let first = sector >> CHUNK_SHIFT;
    let last = end >> CHUNK_SHIFT;
    if last >= CHUNKS.load() {
        return lost();
    }
    if last - first >= MOST_CHUNKS {
        keep_range(sector, sectors);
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
    if let Some(counts) = COUNTS.get_ptr_mut(0) {
        // SAFETY: as above. Added to from every processor at once, so it has to be atomic.
        unsafe { add(&raw mut (*counts).marked) };
    }
}

#[inline(always)]
fn keep_range(sector: u64, sectors: u64) {
    let Some(counts) = COUNTS.get_ptr_mut(0) else {
        return;
    };
    // SAFETY: the map gave the place.
    let at = unsafe { add(&raw mut (*counts).ranges) };
    let Some(range) = RANGES.get_ptr_mut((at % u64::from(MOST_RANGES)) as u32) else {
        return lost();
    };
    // SAFETY: as above. Three writes in this order, which the compiler keeps because they are volatile.
    unsafe {
        core::ptr::write_volatile(&raw mut (*range).sector, sector);
        core::ptr::write_volatile(&raw mut (*range).sectors, sectors);
        core::ptr::write_volatile(&raw mut (*range).turn, at + 1);
    }
}

#[inline(always)]
fn lost() {
    if let Some(counts) = COUNTS.get_ptr_mut(0) {
        // SAFETY: the map gave the place.
        unsafe { add(&raw mut (*counts).lost) };
    }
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

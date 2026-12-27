//! Loads the programs in `agent/ebpf` into the kernel and reads what they mark.

use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering, fence};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use aya::maps::{Map, MapData};
use aya::programs::RawTracePoint;
use aya::{Ebpf, EbpfLoader, include_bytes_aligned};
use touchdown_wire::{self as wire, CHUNK};

use crate::btf::Btf;
use crate::chunks::Chunks;
use crate::copier::{Doubts, Marks};
use crate::server::{self, Server};

static PROGRAMS: &[u8] = include_bytes_aligned!(concat!(env!("OUT_DIR"), "/touchdown-agent-ebpf"));

/// These have to be as in `agent/ebpf/src/main.rs`.
const PAGE: usize = 4096;
const MOST_RANGES: u64 = 1 << 16;

#[repr(C)]
struct Range {
    sector: AtomicU64,
    sectors: AtomicU64,
    turn: AtomicU64,
}

#[repr(C)]
struct Counts {
    issued: AtomicU64,
    completed: AtomicU64,
    ranges: AtomicU64,
    raw: AtomicU64,
    raw_flags: AtomicU64,
    lost: AtomicU64,
}

pub struct Tracker {
    marks: Shared<AtomicU8>,
    ranges: Shared<Range>,
    counts: Shared<Counts>,
    chunks: u64,
    /// Ranges read so far.
    read: u64,
    /// Requests that may have written anywhere, at the time of the last look.
    raw: u64,
    /// How often there were more ranges than there is room for.
    overflowed: u64,
    /// The programs, to ask the kernel how often it left one out.
    asked: Vec<OwnedFd>,
    /// Keeps the programs attached, and lets them go with the agent, however it ends.
    _programs: Ebpf,
}

impl Tracker {
    /// From when this answers, every write to the disk is marked.
    pub fn start(server: &Server) -> Result<Self> {
        let chunks = wire::chunks(server.size);
        let device = server::kernel_number(server.number);
        // There, tasks take turns inside a tracepoint, and three programs for each may not be enough.
        let real_time = std::fs::read_to_string("/sys/kernel/realtime").is_ok_and(|is| is.trim() == "1");
        ensure!(!real_time, "this is a real-time kernel, which is not supported yet");
        let btf = Btf::of_this_kernel()?;
        btf.expect_event("block_rq_issue", 1, "request")?;
        btf.expect_event("block_rq_complete", 3, "request")?;
        // In the order that `agent/ebpf/src/main.rs` has them.
        let places = [
            btf.place("request", "q", 8)?,
            btf.place("request", "cmd_flags", 4)?,
            btf.place("request", "__data_len", 4)?,
            btf.place("request", "__sector", 8)?,
            btf.place("request_queue", "disk", 8)?,
            btf.place("gendisk", "major", 4)?,
            btf.place("gendisk", "first_minor", 4)?,
            btf.place("request", "bio", 8)?,
            btf.place("bio", "bi_next", 8)?,
            btf.start("bio", "bi_iter")? + btf.place("bvec_iter", "bi_sector", 8)?,
            btf.start("bio", "bi_iter")? + btf.place("bvec_iter", "bi_size", 4)?,
        ];
        let mut programs = EbpfLoader::new()
            .override_global("DEVICE", &device, true)
            .override_global("CHUNKS", &chunks, true)
            .override_global("PLACES", &places[..], true)
            .map_max_entries("MARKS", u32::try_from(chunks.div_ceil(PAGE as u64))?)
            .load(PROGRAMS)
            .context("loading the tracker into the kernel; is this run as root?")?;
        let mut asked = Vec::new();
        // The end of a request before its start, so that none is seen to start and not to end.
        let events = [("completed", "block_rq_complete"), ("issued", "block_rq_issue")];
        for (program, event) in events.iter().flat_map(|(program, event)| (1..=3).map(move |copy| (format!("{program}_{copy}"), *event))) {
            let program: &mut RawTracePoint = programs
                .program_mut(&program)
                .context("a program is missing")?
                .try_into()?;
            program.load().with_context(|| format!("the kernel refused the tracker's program for {event}"))?;
            program.attach(event).with_context(|| format!("attaching the tracker to {event}"))?;
            asked.push(program.fd()?.as_fd().try_clone_to_owned()?);
        }
        Ok(Self {
            marks: Shared::new(&programs, "MARKS", chunks as usize)?,
            ranges: Shared::new(&programs, "RANGES", MOST_RANGES as usize)?,
            counts: Shared::new(&programs, "COUNTS", 1)?,
            chunks,
            read: 0,
            raw: 0,
            overflowed: 0,
            asked,
            _programs: programs,
        })
    }

    /// Writes to every filesystem on the disk and looks for the mark, as there are disks and drivers whose writes the
    /// kernel does not report. The file it writes has no name and is gone afterwards.
    pub fn check(&mut self, server: &Server) -> Result<()> {
        let mut checked = 0;
        for mount in server.mounts.iter().filter(|mount| mount.freezes) {
            let Ok(file) = server::scratch_file(mount) else {
                // Mounted read-only, or too full to write to.
                continue;
            };
            server::write_page(&file, b'T')?;
            let chunk = server::place_on_disk(&file, mount)? / CHUNK as u64;
            ensure!(chunk < self.chunks, "{} is not where its partition says", mount.at.display());
            // From a clean start, so that this write and no other sets the mark.
            for byte in *b"DN" {
                self.marks[chunk as usize].store(0, Ordering::SeqCst);
                server::write_page(&file, byte)?;
                ensure!(
                    self.marks[chunk as usize].load(Ordering::SeqCst) != 0,
                    "a write to {} went unseen: this disk cannot be copied safely while the server runs",
                    mount.at.display()
                );
            }
            checked += 1;
        }
        ensure!(checked > 0, "nothing on {} can be written to, so the tracker cannot be checked", server.name);
        let counts = &self.counts[0];
        ensure!(
            counts.issued.load(Ordering::SeqCst) > 0 && counts.completed.load(Ordering::SeqCst) > 0,
            "the tracker saw writes begin or end, and not both"
        );
        ensure!(counts.lost.load(Ordering::SeqCst) == 0, "the tracker lost sight of a write");
        Ok(())
    }

    fn take_ranges(&mut self, into: &mut Chunks) -> Result<()> {
        let kept = || self.counts[0].ranges.load(Ordering::Acquire);
        let until = kept();
        while self.read < until {
            let range = &self.ranges[(self.read % MOST_RANGES) as usize];
            let turn = self.read + 1;
            let began = Instant::now();
            // It was counted and may not be written yet.
            while range.turn.load(Ordering::Acquire) < turn {
                ensure!(began.elapsed() < Duration::from_secs(1), "the tracker did not finish a mark");
                std::hint::spin_loop();
            }
            let sector = range.sector.load(Ordering::Relaxed);
            let sectors = range.sectors.load(Ordering::Relaxed);
            fence(Ordering::Acquire);
            if kept() > self.read + MOST_RANGES {
                // A later one may have been written over it, so nothing is known about what these were.
                self.read = kept();
                self.overflowed += 1;
                into.add_run(0, self.chunks);
                return Ok(());
            }
            let end = sector.checked_add(sectors).and_then(|end| end.checked_mul(512));
            let end = end.context("a write past the end of the disk")?;
            ensure!(sectors > 0 && end.div_ceil(CHUNK as u64) <= self.chunks, "a write past the end of the disk");
            let first = sector * 512 / CHUNK as u64;
            let last = (end - 1) / CHUNK as u64;
            into.add_run(first, last - first + 1);
            self.read = turn;
        }
        Ok(())
    }
}

impl Marks for Tracker {
    fn take(&mut self, into: &mut Chunks) -> Result<()> {
        self.take_ranges(into)?;
        // SAFETY: the marks start at a page, and there are whole pages of them.
        let words = unsafe {
            std::slice::from_raw_parts(
                self.marks.at.as_ptr().cast::<AtomicU64>(),
                self.marks.mapped / 8,
            )
        };
        for (at, word) in words.iter().enumerate() {
            if word.load(Ordering::Relaxed) == 0 {
                continue;
            }
            for chunk in at * 8..at * 8 + 8 {
                if self.marks.at(chunk).swap(0, Ordering::SeqCst) != 0 {
                    into.add(chunk as u64);
                }
            }
        }
        let raw = self.counts[0].raw.load(Ordering::SeqCst);
        if raw != self.raw {
            // They may have written anywhere.
            self.raw = raw;
            into.add_run(0, self.chunks);
        }
        // The disk is read only after the marks are down.
        fence(Ordering::SeqCst);
        ensure!(self.counts[0].lost.load(Ordering::SeqCst) == 0, "the tracker lost sight of a write");
        Ok(())
    }

    fn doubts(&self) -> Result<Doubts> {
        Ok(Doubts {
            left_out: self.asked.iter().map(left_out).sum::<Result<u64>>()?,
            raw: self.raw,
            raw_flags: self.counts[0].raw_flags.load(Ordering::Relaxed),
            overflowed: self.overflowed,
        })
    }
}

/// How often the kernel did not run a program because it was running already, on the same processor.
fn left_out(program: &OwnedFd) -> Result<u64> {
    const BPF_OBJ_GET_INFO_BY_FD: libc::c_long = 15;
    /// Where the kernel's `bpf_prog_info` has the count, since Linux 5.12, as so many numbers of 8 bytes.
    const AT: usize = 26;
    #[repr(C)]
    struct Question {
        program: u32,
        length: u32,
        answer: u64,
    }
    let mut answer = [0_u64; AT + 1];
    let mut question = Question {
        program: program.as_raw_fd() as u32,
        length: size_of_val(&answer) as u32,
        answer: answer.as_mut_ptr() as u64,
    };
    // SAFETY: the kernel writes no more than `length` bytes to `answer`. All of it is nought before, so that the kernel
    // takes none of it for the address of a list to fill.
    let asked = unsafe { libc::syscall(libc::SYS_bpf, BPF_OBJ_GET_INFO_BY_FD, &raw mut question, size_of::<Question>()) };
    if asked != 0 {
        return Err(std::io::Error::last_os_error()).context("asking the kernel about the tracker");
    }
    ensure!(
        question.length as usize == size_of_val(&answer),
        "this kernel does not count when it leaves out a tracker"
    );
    Ok(answer[AT])
}

/// One of the programs' maps, in the agent's own memory.
struct Shared<T> {
    at: NonNull<T>,
    entries: usize,
    mapped: usize,
}

impl<T> Shared<T> {
    fn new(programs: &Ebpf, name: &str, entries: usize) -> Result<Self> {
        let Some(Map::Array(map)) = programs.map(name) else {
            bail!("the tracker has no map {name}");
        };
        let map: &MapData = map;
        let mapped = (entries * size_of::<T>()).next_multiple_of(PAGE);
        // SAFETY: a new mapping of a map that is at least this long, which the kernel checks.
        let at = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                mapped,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                map.fd().as_fd().as_raw_fd(),
                0,
            )
        };
        if at == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error()).with_context(|| format!("mapping {name}"));
        }
        Ok(Self {
            at: NonNull::new(at.cast()).context("a mapping at nought")?,
            entries,
            mapped,
        })
    }

    /// Also answers for entries past the last, up to the end of its page: these are there, and are never marked.
    fn at(&self, entry: usize) -> &T {
        assert!((entry + 1) * size_of::<T>() <= self.mapped);
        // SAFETY: inside the mapping, which lives as long as `self`. The kernel writes to it too, and every `T` here
        // is made of atomics.
        unsafe { self.at.add(entry).as_ref() }
    }
}

impl<T> std::ops::Index<usize> for Shared<T> {
    type Output = T;
    fn index(&self, entry: usize) -> &T {
        assert!(entry < self.entries);
        self.at(entry)
    }
}

impl<T> Drop for Shared<T> {
    fn drop(&mut self) {
        // SAFETY: mapped by `new`, and nothing borrows from it any more.
        unsafe { libc::munmap(self.at.as_ptr().cast(), self.mapped) };
    }
}

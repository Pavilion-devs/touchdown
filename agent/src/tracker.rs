//! Loads the programs in `agent/ebpf` into the kernel and reads what they mark.

use std::fs;
use std::os::fd::{AsFd, AsRawFd};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering, fence};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use aya::maps::{Map, MapData};
use aya::programs::TracePoint;
use aya::{Ebpf, EbpfLoader, include_bytes_aligned};
use touchdown_wire::{self as wire, CHUNK};

use crate::chunks::Chunks;
use crate::copier::Marks;
use crate::server::{self, Server};

static PROGRAMS: &[u8] = include_bytes_aligned!(concat!(env!("OUT_DIR"), "/touchdown-agent-ebpf"));

/// These have to be as in `agent/ebpf/src/main.rs`.
const PAGE: usize = 4096;
const MOST_RANGES: u64 = 4096;
const LETTERS: u32 = 32;

#[repr(C)]
struct Range {
    sector: AtomicU64,
    sectors: AtomicU64,
    turn: AtomicU64,
}

#[repr(C)]
struct Counts {
    marked: AtomicU64,
    ranges: AtomicU64,
    lost: AtomicU64,
}

pub struct Tracker {
    marks: Shared<AtomicU8>,
    ranges: Shared<Range>,
    counts: Shared<Counts>,
    chunks: u64,
    /// Ranges read so far.
    read: u64,
    /// Requests lost at the time of the last look.
    lost: u64,
    /// Keeps the programs attached, and lets them go with the agent, however it ends.
    _programs: Ebpf,
}

impl Tracker {
    /// From when this answers, every write to the disk is marked.
    pub fn start(server: &Server) -> Result<Self> {
        let chunks = wire::chunks(server.size);
        let device = server::kernel_number(server.number);
        let events = events()?;
        let issue = letters(&events, "block_rq_issue")?;
        let complete = letters(&events, "block_rq_complete")?;
        let mut programs = EbpfLoader::new()
            .override_global("DEVICE", &device, true)
            .override_global("CHUNKS", &chunks, true)
            .override_global("LETTERS_AT_ISSUE", &issue, true)
            .override_global("LETTERS_AT_COMPLETE", &complete, true)
            .map_max_entries("MARKS", u32::try_from(chunks.div_ceil(PAGE as u64))?)
            .load(PROGRAMS)
            .context("loading the tracker into the kernel; is this run as root?")?;
        for (program, event) in [("completed", "block_rq_complete"), ("issued", "block_rq_issue")] {
            let program: &mut TracePoint = programs
                .program_mut(program)
                .context("a program is missing")?
                .try_into()?;
            program.load().with_context(|| format!("the kernel refused the tracker's program for {event}"))?;
            program.attach("block", event)?;
        }
        Ok(Self {
            marks: Shared::new(&programs, "MARKS", chunks as usize)?,
            ranges: Shared::new(&programs, "RANGES", MOST_RANGES as usize)?,
            counts: Shared::new(&programs, "COUNTS", 1)?,
            chunks,
            read: 0,
            lost: 0,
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
            for byte in [b'D', b'N'] {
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
        ensure!(self.counts[0].lost.load(Ordering::SeqCst) == 0, "the tracker lost sight of a write");
        Ok(())
    }

    /// Requests marked since the start.
    pub fn marked(&self) -> u64 {
        self.counts[0].marked.load(Ordering::Relaxed)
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
                into.add_run(0, self.chunks);
                return Ok(());
            }
            let first = sector * 512 / CHUNK as u64;
            let last = (sector + sectors - 1) * 512 / CHUNK as u64;
            ensure!(last < self.chunks, "a write past the end of the disk");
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
        // The disk is read only after the marks are down.
        fence(Ordering::SeqCst);
        let lost = self.counts[0].lost.load(Ordering::SeqCst);
        if lost != self.lost {
            bail!("the tracker lost sight of {} writes", lost - self.lost);
        }
        Ok(())
    }
}

/// Where the kernel describes the tracepoints of its block layer.
fn events() -> Result<PathBuf> {
    ["/sys/kernel/tracing", "/sys/kernel/debug/tracing"]
        .iter()
        .map(|root| Path::new(root).join("events/block"))
        .find(|events| events.is_dir())
        .context("the kernel does not show its tracepoints; is this run as root, with tracefs mounted?")
}

/// How far past `LETTERS` this kernel puts the letters, after making sure that all the rest is where the programs look.
fn letters(events: &Path, event: &str) -> Result<u32> {
    let format = events.join(event).join("format");
    let format = fs::read_to_string(&format).with_context(|| format.display().to_string())?;
    let at = |name: &str| -> Result<u32> {
        let line = format
            .lines()
            .find(|line| {
                line.split(';').next().is_some_and(|field| {
                    field.trim_start().starts_with("field:")
                        && field.rsplit(' ').next().is_some_and(|last| last.split('[').next() == Some(name))
                })
            })
            .with_context(|| format!("{event} has no {name} on this kernel"))?;
        let at = line.split("offset:").nth(1).and_then(|rest| rest.split(';').next());
        Ok(at.context("a field without a place")?.parse()?)
    };
    for (name, place) in [("dev", 8), ("sector", 16), ("nr_sector", 24)] {
        ensure!(at(name)? == place, "{event} has {name} in another place on this kernel");
    }
    at("rwbs")?
        .checked_sub(LETTERS)
        .filter(|past| *past < 8)
        .with_context(|| format!("{event} has its letters in another place on this kernel"))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_are_found_where_each_kernel_has_them() {
        let events = std::env::temp_dir().join(format!("touchdown-events-{}", std::process::id()));
        let write = |event: &str, sector: u32, letters: u32| {
            fs::create_dir_all(events.join(event)).unwrap();
            let format = format!(
                "name: {event}\nformat:\n\tfield:unsigned short common_type;\toffset:0;\tsize:2;\tsigned:0;\n\n\
                 \tfield:dev_t dev;\toffset:8;\tsize:4;\tsigned:0;\n\tfield:sector_t sector;\toffset:{sector};\tsize:8;\tsigned:0;\n\
                 \tfield:unsigned int nr_sector;\toffset:24;\tsize:4;\tsigned:0;\n\
                 \tfield:char rwbs[8];\toffset:{letters};\tsize:8;\tsigned:0;\n"
            );
            fs::write(events.join(event).join("format"), format).unwrap();
        };
        write("old", 16, 32);
        write("new", 16, 34);
        write("moved", 20, 32);
        write("far", 16, 48);
        assert_eq!(letters(&events, "old").unwrap(), 0);
        assert_eq!(letters(&events, "new").unwrap(), 2);
        assert!(letters(&events, "moved").is_err());
        assert!(letters(&events, "far").is_err());
        fs::remove_dir_all(&events).unwrap();
    }
}

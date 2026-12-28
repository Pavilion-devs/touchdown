//! Copies a disk that is being written to.
//!
//! The copy is made in rounds. The first sends every chunk, and each later one sends what was written during the one
//! before. A chunk is unmarked first and read after, so a write that comes in between marks it again. What a copy of a
//! disk holds between rounds is of no one moment, and must never be started. Only a cut is: the server's writes are
//! held for the short while it takes to read the last chunks.
//!
//! Nothing here knows about Linux, so all of it is tested against a disk that writes at the worst moments.

use std::fmt;
use std::io;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::json;
use touchdown_wire::{self as wire, CHUNK, Hash, MOST_DATA};

use crate::chunks::Chunks;
use crate::say;

/// The most chunks read and sent at once.
const MOST_RUN: u64 = (MOST_DATA / CHUNK) as u64;

pub trait Disk {
    fn size(&self) -> u64;
    /// Reads from the disk itself, never from a memory of it.
    fn read(&mut self, first: u64, count: u64) -> io::Result<&[u8]>;
}

/// What kept the marks from being plain, since the start.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Doubts {
    /// The kernel left out one of the programs that mark, and another was there to do it.
    pub left_out: u64,
    /// Requests that may have written anywhere, after which the whole disk is looked at again.
    pub raw: u64,
    /// The kernel's flags of the last of them.
    pub raw_flags: u64,
    /// More large requests between two looks than there is room to keep, after which it is looked at again too.
    pub overflowed: u64,
}

/// What has been written to the disk.
pub trait Marks {
    /// Moves every mark into `into`. Fails when a write may have gone unmarked.
    fn take(&mut self, into: &mut Chunks) -> Result<()>;
    fn doubts(&self) -> Result<Doubts> {
        Ok(Doubts::default())
    }
    /// Gives the disk a moment to report a write.
    fn wait(&self) {
        thread::sleep(Duration::from_millis(1));
    }
}

/// The way to the receiver. An error of the kind `InvalidData` is final, and any other means that the link broke.
pub trait Link {
    fn data(&mut self, first: u64, bytes: &[u8]) -> io::Result<()>;
    fn blank(&mut self, first: u64, count: u64) -> io::Result<()>;
    /// Answers when everything sent before would outlast a power cut.
    fn sync(&mut self) -> io::Result<()>;
    /// As `sync`, and answers the hash of the copy, which the receiver has read back.
    fn cut(&mut self) -> io::Result<Hash>;
    /// From now on the link is taken as broken when the other side is not there for that long, and is as fast as that.
    fn patience(&mut self, patience: Patience);
    /// Gives this link up. Whatever is asked of it from now on says that it broke, and an answer that comes late is not
    /// taken for another.
    fn end(&mut self);
}

pub trait Dial {
    type Link: Link;
    /// Answers a link, and whether the receiver still has what was synced on the last one. If not, its disk is blank.
    /// The error is `NoWay` if the receiver may be there later, and any other one is final.
    fn dial(&mut self, patience: Patience) -> Result<(Self::Link, bool)>;
}

/// How long to put up with a receiver that is not there, and with a slow link.
#[derive(Clone, Copy, Debug)]
pub struct Patience {
    /// Until the link is taken as broken.
    pub silence: Duration,
    /// How long to try for a new one then.
    pub dial: Duration,
    /// Whether somebody waits for it, so that it goes as fast as it can, whatever limit the user has set.
    pub hurry: bool,
}

impl Patience {
    /// A copy may take hours, and nobody waits for it.
    pub const COPYING: Self = Self { silence: Duration::from_secs(20), dial: Duration::from_secs(120), hurry: false };
    /// Somebody waits for a landing, and from some moment on everybody who wants something of the server does.
    pub const LANDING: Self = Self { silence: Duration::from_secs(5), dial: Duration::from_secs(10), hurry: true };
}

/// The receiver was not there for as long as `Patience` allows. What was copied is not lost by that, and whatever is asked
/// of the copier next tries again.
#[derive(Debug)]
pub struct NoWay;

impl fmt::Display for NoWay {
    fn fmt(&self, to: &mut fmt::Formatter) -> fmt::Result {
        write!(to, "there is no way to the receiver")
    }
}

/// The server writes about as fast as the line can carry, so its last blocks would take longer than it may be held. That is
/// known before anybody has to wait.
#[derive(Debug)]
pub struct TooMuch {
    /// How long they would take.
    pub about: Duration,
}

impl fmt::Display for TooMuch {
    fn fmt(&self, to: &mut fmt::Formatter) -> fmt::Result {
        write!(
            to,
            "it writes about as fast as its line to Virtax can carry, and nobody would be served for more than {:.0} s. \
             Land when it writes less, or let --pause allow for more",
            self.about.as_secs_f32()
        )
    }
}

/// Holds back the server's writes.
pub trait Freezer {
    /// Has the server write out what waits in its memory, so that there is little left to do in a freeze.
    fn settle(&mut self) -> Result<()>;
    /// How many bytes of memory the server can do without right now.
    fn spare_memory(&self) -> Result<u64>;
    /// Holds all writes, for `longest` at the most: past that they go on, whatever becomes of the agent.
    fn freeze(&mut self, longest: Duration) -> Result<()>;
    /// Whether writes have been held since the freeze, and still are.
    fn held(&mut self) -> Result<bool>;
    /// Lets writes go on, and answers whether they had been held until now.
    fn thaw(&mut self) -> Result<bool>;
}

#[derive(Clone, Debug)]
pub struct Rules {
    /// Sync after this many bytes, so that a broken link costs no more than that.
    pub sync_every: u64,
    /// A round with no more than this to look at is small enough to freeze after.
    pub small: u64,
    /// Freeze after this many rounds even if they do not get small.
    pub most_rounds: u32,
    /// The most that is read into memory during a freeze, at the first try. Every other one may take twice as much as
    /// the one before, as a server that writes a lot never leaves little.
    pub most_left: u64,
    /// The most that is ever read into memory. The last try reads nothing into it.
    pub most_memory: u64,
    pub longest_freeze: Duration,
    /// When the last blocks are about to take longer than this, that is told before the server is held.
    pub long_freeze: Duration,
    /// How often to try a cut before giving up.
    pub tries: u32,
    /// How long after a write is on the disk the disk may take to say so.
    pub slowest_write: Duration,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            sync_every: 256 << 20,
            small: 16 << 20,
            most_rounds: 12,
            most_left: 128 << 20,
            most_memory: 1 << 30,
            longest_freeze: Duration::from_secs(5),
            long_freeze: Duration::from_secs(3),
            tries: 5,
            // After this long Linux itself takes a request as failed.
            slowest_write: Duration::from_secs(30),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Round {
    /// Chunks that had been written to.
    pub marked: u64,
    /// Bytes that went over the link, without those that turned out to be as before.
    pub sent: u64,
}

#[derive(Clone, Debug)]
pub struct Cut {
    /// How long the server's writes were held, or are held so far when they still are.
    pub frozen: Duration,
    /// Chunks read during the freeze.
    pub left: u64,
    pub hash: Hash,
    pub tries: u32,
    /// Why the try before this one was not good, if there was one.
    pub why: String,
}

/// How far a round has got: chunks done, chunks in all.
pub type Progress<'a> = &'a mut dyn FnMut(u64, u64) -> Result<()>;

pub struct Copier<D, M, T: Dial> {
    disk: D,
    marks: M,
    dial: T,
    link: T::Link,
    patience: Patience,
    pub rules: Rules,
    size: u64,
    /// What the receiver's copy holds, or will once all that was sent arrives.
    copy: Vec<Hash>,
    /// Chunks that may differ from the copy.
    dirty: Chunks,
    /// Chunks sent since the last sync.
    unsynced: Chunks,
    /// Chunks of which the receiver may not have what `copy` says, as the link broke before they were synced.
    doubtful: Chunks,
    sent: u64,
    sent_since_sync: u64,
    audit_at: u64,
    /// How long it took last to send what had changed. In that time about as much changes again, which is what is left when
    /// the server is held.
    behind: Duration,
}

impl<D: Disk, M: Marks, T: Dial> Copier<D, M, T> {
    /// The marks must be set from before this is called, as the first round reads the disk without a mark.
    pub fn new(disk: D, marks: M, mut dial: T, rules: Rules) -> Result<Self> {
        let size = disk.size();
        let chunks = wire::chunks(size);
        let patience = Patience::COPYING;
        let (link, _) = dial.dial(patience)?;
        Ok(Self {
            disk,
            marks,
            dial,
            link,
            patience,
            rules,
            size,
            copy: wire::blank_hashes(size),
            dirty: Chunks::all(chunks),
            unsynced: Chunks::none(chunks),
            doubtful: Chunks::none(chunks),
            sent: 0,
            sent_since_sync: 0,
            audit_at: 0,
            behind: Duration::ZERO,
        })
    }

    pub fn patience(&mut self, patience: Patience) {
        self.patience = patience;
        self.link.patience(patience);
    }

    /// Sends all that was written since the last round, and answers once it is safe on the other side.
    pub fn round(&mut self, progress: Progress) -> Result<Round> {
        let before = self.sent;
        self.marks.take(&mut self.dirty)?;
        let mut todo = self.dirty.take();
        let marked = todo.count();
        let mut at = 0;
        while let Some((first, count)) = todo.take_run(at, MOST_RUN) {
            at = first + count;
            let sent = self.read_and_send(first, count)?;
            let sent = match sent {
                Ok(()) if self.sent_since_sync >= self.rules.sync_every => self.sync(),
                other => other,
            };
            if let Err(why) = sent {
                self.dirty.add_run(first, count);
                self.dirty.add_all(&todo);
                self.redial(why)?;
                // The receiver may have lost everything, so start over with what is dirty now.
                todo = self.dirty.take();
                at = 0;
            }
            progress(marked.saturating_sub(todo.count()), marked)?;
        }
        if let Err(why) = self.sync() {
            self.redial(why)?;
        }
        Ok(Round { marked, sent: self.sent - before })
    }

    /// Makes the copy the disk as it is at one moment. With `hold` the server's writes stay held after it, and else
    /// they go on as soon as the last chunks are read, before they are even sent.
    pub fn cut(&mut self, freezer: &mut dyn Freezer, hold: bool) -> Result<Cut> {
        let mut why = String::new();
        for tries in 1..=self.rules.tries {
            let Some(()) = self.catch_up(freezer)? else {
                why = "the link broke".into();
                continue;
            };
            if hold && self.behind > self.rules.long_freeze {
                // The new server has to start within that time too.
                if self.behind > self.rules.longest_freeze / 4 * 3 {
                    return Err(anyhow!(TooMuch { about: self.behind }));
                }
                say(json!({"event": "much_left", "seconds": self.behind.as_secs_f32()}));
            }
            // Set aside before the freeze, as the server may have to give up some of its own for it.
            let most_left = self.rules.most_left << (tries - 1).min(16);
            let most_left = most_left.min(self.rules.most_memory).min(freezer.spare_memory()?);
            let last_try = tries == self.rules.tries;
            let room = Vec::with_capacity(if hold || last_try { 0 } else { most_left as usize });
            let began = Instant::now();
            let usual = self.patience;
            if hold || last_try {
                self.patience(Patience { hurry: true, ..usual });
            }
            let frozen = freezer.freeze(self.rules.longest_freeze);
            if frozen.is_err() {
                self.patience(usual);
            }
            frozen?;
            let tried = if hold {
                self.cut_and_hold(freezer, began)
            } else if last_try {
                // The last try takes no memory, and holds the server for as long as it takes to send what is left.
                self.cut_and_hold(freezer, began).and_then(|held| match held {
                    Ok((left, _, hash)) if freezer.thaw()? => Ok(Ok((left, Some(began.elapsed()), hash))),
                    Ok(_) => Ok(Err("the freeze ran out of time".into())),
                    Err(reason) => Ok(Err(reason)),
                })
            } else {
                self.cut_and_go_on(freezer, began, room)
            };
            self.patience(usual);
            match tried {
                Ok(Ok((left, frozen, hash))) => {
                    return Ok(Cut { frozen: frozen.unwrap_or_else(|| began.elapsed()), left, hash, tries, why });
                }
                Ok(Err(reason)) => why = reason,
                Err(error) => {
                    let _ = freezer.thaw();
                    return Err(error);
                }
            }
            freezer.thaw()?;
        }
        bail!("no clean cut in {} tries; the last time, {why}", self.rules.tries)
    }

    /// Gets the copy as close to the disk as it will get while the server writes. Answers nothing if the link broke.
    pub fn catch_up(&mut self, freezer: &mut dyn Freezer) -> Result<Option<()>> {
        let mut last = u64::MAX;
        // The first time, the receiver may have the whole disk to read back, which takes long. So that comes before the
        // rounds that count.
        for round in 0..=self.rules.most_rounds {
            freezer.settle()?;
            let began = Instant::now();
            let written = self.round(&mut |_, _| Ok(()))?.marked * CHUNK as u64;
            // The receiver reads back what it has so far, so that it has little left to do while the server is held.
            // Not if the link broke at the end of the round: some of what was sent is then still to be sent again.
            if !self.doubtful.is_empty() || self.finish_cut()?.is_none() {
                return Ok(None);
            }
            self.behind = began.elapsed();
            // Somebody waits for this, and a server that writes about as fast as the line can carry takes minutes.
            if self.behind > Duration::from_secs(5) {
                let seconds = self.behind.as_secs_f32();
                say(json!({"event": "catching_up", "changed": written, "seconds": seconds}));
            }
            // More rounds do not help when each has as much to do as the one before.
            if round > 0 && (written <= self.rules.small || written > last / 4 * 3) {
                break;
            }
            if round > 0 {
                last = written;
            }
        }
        freezer.settle()?;
        self.round(&mut |_, _| Ok(()))?;
        // A round leaves nothing to do unless the link broke at its end, and then it may be a lot.
        if !self.dirty.is_empty() {
            return Ok(None);
        }
        freezer.settle()?;
        Ok(Some(()))
    }

    /// The outer error is final, and the inner one a reason to try again. Without a time, writes are still held.
    #[allow(clippy::type_complexity)]
    fn cut_and_go_on(
        &mut self,
        freezer: &mut dyn Freezer,
        began: Instant,
        mut room: Vec<u8>,
    ) -> Result<Result<(u64, Option<Duration>, Hash), String>> {
        self.marks.take(&mut self.dirty)?;
        let left = self.dirty.count();
        if left * CHUNK as u64 > room.capacity() as u64 {
            return Ok(Err(format!("{left} chunks were left to read")));
        }
        let mut last = self.dirty.take();
        let all = last.clone();
        let mut held = Vec::new();
        while let Some((first, count)) = last.take_run(0, MOST_RUN) {
            let from = room.len();
            room.extend_from_slice(self.disk.read(first, count)?);
            held.push((first, from..room.len()));
        }
        self.marks.take(&mut self.dirty)?;
        let written = self.dirty.count();
        let was_frozen = freezer.thaw()?;
        let frozen = began.elapsed();
        if written > 0 || !was_frozen {
            self.dirty.add_all(&all);
            return Ok(Err(if was_frozen {
                format!("{written} chunks were written during the freeze")
            } else {
                "the freeze ran out of time".into()
            }));
        }
        for (first, bytes) in held {
            if let Err(error) = self.send(first, &room[bytes]) {
                self.dirty.add_all(&all);
                self.redial(error)?;
                return Ok(Err("the link broke".into()));
            }
        }
        match self.finish_cut()? {
            Some(hash) => Ok(Ok((left, Some(frozen), hash))),
            None => Ok(Err("the link broke".into())),
        }
    }

    #[allow(clippy::type_complexity)]
    fn cut_and_hold(
        &mut self,
        freezer: &mut dyn Freezer,
        began: Instant,
    ) -> Result<Result<(u64, Option<Duration>, Hash), String>> {
        let mut left = 0;
        let hash = loop {
            // The disk stands still, so that a round that has to be sent again reads the same.
            left += self.round(&mut |_, _| Ok(()))?.marked;
            if began.elapsed() > self.rules.longest_freeze {
                return Ok(Err("the freeze ran out of time".into()));
            }
            if self.dirty.is_empty()
                && let Some(hash) = self.finish_cut()?
            {
                break hash;
            }
        };
        self.marks.take(&mut self.dirty)?;
        let written = self.dirty.count();
        if written > 0 {
            return Ok(Err(format!("{written} chunks were written during the freeze")));
        }
        // Asked last. A server that was let go writes into its memory first, so the marks may not tell for a while.
        if !freezer.held()? {
            return Ok(Err("the freeze ran out of time".into()));
        }
        Ok(Ok((left, None, hash)))
    }

    /// Has the receiver read back what it holds, and compares. Without an answer the link broke, and is there again.
    /// Nothing may be in doubt when this is called.
    fn finish_cut(&mut self) -> Result<Option<Hash>> {
        debug_assert!(self.doubtful.is_empty());
        match self.link.cut() {
            Ok(theirs) => {
                self.synced();
                if theirs != wire::hash_of_hashes(&self.copy) {
                    bail!("the copy on Virtax does not match what was sent to it");
                }
                Ok(Some(theirs))
            }
            Err(why) => {
                self.redial(why)?;
                Ok(None)
            }
        }
    }

    /// Reads a little of the disk and compares it with the copy, to find a write that was never marked. There should
    /// be none, and one that is found ends the move. Answers whether it has now looked at the whole disk once more.
    ///
    /// This can be done while the server writes. A chunk that reads differently has its mark set, or gets it as soon as
    /// the disk reports the write: the mark from before the write may be gone, if a round took it and read the chunk
    /// when the write was still on its way.
    pub fn audit(&mut self) -> Result<bool> {
        let chunks = wire::chunks(self.size);
        let first = self.audit_at;
        let count = MOST_RUN.min(chunks - first);
        let bytes = self.disk.read(first, count)?;
        let mut differ = Vec::new();
        for (chunk, bytes) in (first..).zip(bytes.chunks(CHUNK)) {
            if wire::hash(bytes) != self.copy[chunk as usize] {
                differ.push(chunk);
            }
        }
        if !differ.is_empty() {
            let began = Instant::now();
            loop {
                self.marks.take(&mut self.dirty)?;
                let Some(chunk) = differ.iter().find(|chunk| !self.dirty.has(**chunk)) else {
                    break;
                };
                if began.elapsed() > self.rules.slowest_write {
                    bail!(
                        "chunk {chunk} of the disk changed and no write to it was seen: this disk cannot be copied safely"
                    );
                }
                self.marks.wait();
            }
        }
        self.audit_at = (first + count) % chunks;
        Ok(self.audit_at == 0)
    }

    pub fn doubts(&self) -> Result<Doubts> {
        self.marks.doubts()
    }

    /// Bytes sent so far.
    pub fn sent(&self) -> u64 {
        self.sent
    }

    fn read_and_send(&mut self, first: u64, count: u64) -> Result<io::Result<()>> {
        let bytes = self.disk.read(first, count).with_context(|| format!("reading the disk at chunk {first}"))?;
        // Not `self.send`, which would borrow the disk too.
        Ok(send(
            &mut self.link,
            &mut self.copy,
            &mut self.unsynced,
            &mut self.doubtful,
            &mut self.sent,
            &mut self.sent_since_sync,
            first,
            bytes,
        ))
    }

    fn send(&mut self, first: u64, bytes: &[u8]) -> io::Result<()> {
        send(
            &mut self.link,
            &mut self.copy,
            &mut self.unsynced,
            &mut self.doubtful,
            &mut self.sent,
            &mut self.sent_since_sync,
            first,
            bytes,
        )
    }

    fn sync(&mut self) -> io::Result<()> {
        self.link.sync()?;
        self.synced();
        Ok(())
    }

    fn synced(&mut self) {
        self.unsynced.clear();
        self.sent_since_sync = 0;
    }

    /// Gets a new link after `why`. What had not been synced has to be sent again.
    fn redial(&mut self, why: io::Error) -> Result<()> {
        if why.kind() == io::ErrorKind::InvalidData {
            return Err(why).context("the receiver");
        }
        self.link.end();
        let (link, still_there) =
            self.dial.dial(self.patience).with_context(|| format!("the link broke ({why}) and did not come back"))?;
        self.link = link;
        if still_there {
            self.dirty.add_all(&self.unsynced);
            self.doubtful.add_all(&self.unsynced);
        } else {
            self.copy = wire::blank_hashes(self.size);
            self.dirty = Chunks::all(wire::chunks(self.size));
            self.doubtful.clear();
        }
        self.synced();
        Ok(())
    }
}

/// Sends the chunks in `bytes` that differ from the copy.
#[allow(clippy::too_many_arguments)]
fn send(
    link: &mut impl Link,
    copy: &mut [Hash],
    unsynced: &mut Chunks,
    doubtful: &mut Chunks,
    sent: &mut u64,
    sent_since_sync: &mut u64,
    first: u64,
    bytes: &[u8],
) -> io::Result<()> {
    #[derive(PartialEq, Clone, Copy)]
    enum What {
        Same,
        Blank,
        Data,
    }
    let mut run = (What::Same, 0, 0);
    let mut flush = |(what, from, to): (What, usize, usize)| -> io::Result<()> {
        let at = first + (from / CHUNK) as u64;
        match what {
            What::Same => return Ok(()),
            What::Blank => link.blank(at, (to - from).div_ceil(CHUNK) as u64)?,
            What::Data => {
                link.data(at, &bytes[from..to])?;
                *sent += (to - from) as u64;
            }
        }
        *sent_since_sync += (to - from) as u64;
        Ok(())
    };
    for (index, chunk) in bytes.chunks(CHUNK).enumerate() {
        let number = first + index as u64;
        let hash = wire::hash(chunk);
        let what = if hash == copy[number as usize] && !doubtful.has(number) {
            What::Same
        } else if chunk.iter().all(|byte| *byte == 0) {
            What::Blank
        } else {
            What::Data
        };
        if what != What::Same {
            // Before it is sent, as it may arrive even if sending it fails.
            copy[number as usize] = hash;
            unsynced.add(number);
            doubtful.remove(number);
        }
        let from = index * CHUNK;
        if what != run.0 {
            flush(run)?;
            run = (what, from, from);
        }
        run.2 = from + chunk.len();
    }
    flush(run)
}

#[cfg(test)]
#[path = "copier_tests.rs"]
mod tests;

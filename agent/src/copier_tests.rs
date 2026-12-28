//! A pretend server that writes at the worst moments: before, halfway through and after every read, with writes that
//! have been handed to the disk but are not on it yet, and a link that breaks at any message.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;

const CHUNKS: u64 = 48;
/// The last chunk is a short one.
const SIZE: usize = CHUNKS as usize * CHUNK - 3 * 512;

struct Random(u64);

impl Random {
    fn next(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % below
    }
    fn one_in(&mut self, times: u64) -> bool {
        times > 0 && self.next(times) == 0
    }
}

struct Write {
    at: usize,
    byte: u8,
    length: usize,
    done: bool,
}

struct World {
    random: Random,
    disk: Vec<u8>,
    marks: Chunks,
    pending: Vec<Write>,
    frozen: bool,
    at_freeze: Vec<u8>,
    copy: Vec<u8>,
    /// What was sent and may not have arrived: only a sync says that it has.
    under_way: Vec<(usize, Vec<u8>)>,
    writes: u64,
    /// One in this many writes goes unmarked.
    unmarked: u64,
    /// One in this many messages breaks the link.
    breaks: u64,
    /// One in this many broken links finds a receiver that has lost everything.
    forgets: u64,
    /// One in this many messages changes a byte of the copy.
    spoils: u64,
    /// Writes go on during a freeze, as those to swap do.
    leaky: bool,
    /// Freezes that run out of time before the agent is done.
    slow_freezes: u32,
    /// Messages until the watchdog lets go of a server that is held, if it does.
    patience: Option<u32>,
    /// One in so many times the receiver is away for longer than there is patience, or never if this is 0.
    away: u64,
    /// The link broke, and there is no other yet.
    apart: bool,
    /// Memory that the server can do without.
    spare: u64,
    /// Something happens one in `calm` times, and then up to `busy` things.
    calm: u64,
    busy: u64,
    breaks_seen: u32,
}

impl World {
    fn new(seed: u64) -> Rc<RefCell<Self>> {
        let mut random = Random(seed * 2 + 1);
        for _ in 0..8 {
            random.next(2);
        }
        let mut disk = vec![0; SIZE];
        for chunk in disk.chunks_mut(CHUNK) {
            if !random.one_in(3) {
                chunk.fill(random.next(256) as u8);
            }
        }
        Rc::new(RefCell::new(Self {
            random,
            disk,
            marks: Chunks::none(CHUNKS),
            pending: Vec::new(),
            frozen: false,
            at_freeze: Vec::new(),
            copy: vec![0; SIZE],
            under_way: Vec::new(),
            writes: 0,
            unmarked: 0,
            breaks: 0,
            forgets: 0,
            spoils: 0,
            leaky: false,
            slow_freezes: 0,
            patience: None,
            away: 0,
            apart: false,
            spare: u64::MAX,
            calm: 6,
            busy: 3,
            breaks_seen: 0,
        }))
    }

    fn mark(&mut self, at: usize, length: usize) {
        for chunk in at / CHUNK..=(at + length - 1) / CHUNK {
            self.marks.add(chunk as u64);
        }
    }

    /// Something happens on the server: a write is handed to the disk, lands on it, or is reported done.
    fn live(&mut self) {
        if !self.random.one_in(self.calm) {
            return;
        }
        for _ in 0..self.random.next(self.busy + 1) {
            if (self.frozen && !self.leaky) || self.busy == 0 {
                return;
            }
            match self.random.next(3) {
                0 => {
                    let length = 512 << self.random.next(9);
                    let at = self.random.next(((SIZE - length) / 512 + 1) as u64) as usize * 512;
                    let byte = [0, self.random.next(256) as u8][self.random.next(2) as usize];
                    self.writes += 1;
                    if !self.random.one_in(self.unmarked) {
                        self.mark(at, length);
                        self.pending.push(Write { at, byte, length, done: false });
                    } else {
                        self.disk[at..at + length].fill(!byte);
                    }
                }
                _ if self.pending.is_empty() => {}
                1 => {
                    let one = self.random.next(self.pending.len() as u64) as usize;
                    self.land(one);
                }
                _ => {
                    let one = self.random.next(self.pending.len() as u64) as usize;
                    self.finish(one);
                }
            }
        }
    }

    fn arrive(&mut self) {
        for (at, bytes) in std::mem::take(&mut self.under_way) {
            self.copy[at..at + bytes.len()].copy_from_slice(&bytes);
        }
    }

    fn land(&mut self, one: usize) {
        let Write { at, byte, length, .. } = self.pending[one];
        if !std::mem::replace(&mut self.pending[one].done, true) {
            self.disk[at..at + length].fill(byte);
        }
    }

    fn finish(&mut self, one: usize) {
        self.land(one);
        let write = self.pending.remove(one);
        self.mark(write.at, write.length);
    }
}

type Shared = Rc<RefCell<World>>;

struct FakeDisk(Shared, Vec<u8>);

impl Disk for FakeDisk {
    fn size(&self) -> u64 {
        SIZE as u64
    }
    fn read(&mut self, first: u64, count: u64) -> io::Result<&[u8]> {
        let mut world = self.0.borrow_mut();
        self.1.clear();
        world.live();
        // A read is not of one moment either: writes land between its sectors.
        for sector in 0..wire::length(SIZE as u64, first, count) as usize / 512 {
            if sector % 61 == 30 {
                world.live();
            }
            let at = first as usize * CHUNK + sector * 512;
            self.1.extend_from_slice(&world.disk[at..at + 512]);
        }
        world.live();
        Ok(&self.1)
    }
}

struct FakeMarks(Shared);

impl Marks for FakeMarks {
    fn take(&mut self, into: &mut Chunks) -> Result<()> {
        let mut world = self.0.borrow_mut();
        world.live();
        into.add_all(&world.marks.take());
        world.live();
        Ok(())
    }
    fn wait(&self) {}
}

struct FakeLink(Shared);

impl FakeLink {
    fn message(&mut self) -> io::Result<()> {
        let mut world = self.0.borrow_mut();
        world.live();
        if world.apart {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if world.frozen
            && let Some(left) = &mut world.patience
        {
            *left = left.saturating_sub(1);
            if *left == 0 {
                world.frozen = false;
            }
        }
        let breaks = world.breaks;
        if world.random.one_in(breaks) {
            world.breaks_seen += 1;
            // The first few of the messages under way still arrive, and the rest never does.
            let some = world.under_way.len() as u64 + 1;
            let some = world.random.next(some) as usize;
            world.under_way.truncate(some);
            world.arrive();
            world.apart = true;
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let spoils = world.spoils;
        if world.random.one_in(spoils) {
            let at = world.random.next(SIZE as u64) as usize;
            world.copy[at] ^= 1;
        }
        Ok(())
    }
}

impl Link for FakeLink {
    fn data(&mut self, first: u64, bytes: &[u8]) -> io::Result<()> {
        let at = first as usize * CHUNK;
        self.0.borrow_mut().under_way.push((at, bytes.to_vec()));
        self.message()
    }
    fn blank(&mut self, first: u64, count: u64) -> io::Result<()> {
        let length = wire::length(SIZE as u64, first, count) as usize;
        self.data(first, &vec![0; length])
    }
    fn sync(&mut self) -> io::Result<()> {
        self.message()?;
        self.0.borrow_mut().arrive();
        // It may all have arrived, and only the answer is lost.
        self.message()
    }
    fn cut(&mut self) -> io::Result<Hash> {
        self.sync()?;
        let world = self.0.borrow();
        let hashes: Vec<Hash> = world.copy.chunks(CHUNK).map(wire::hash).collect();
        Ok(wire::hash_of_hashes(&hashes))
    }
    fn patience(&mut self, _: Patience) {}
    fn end(&mut self) {
        self.0.borrow_mut().apart = true;
    }
}

struct FakeDial(Shared);

impl Dial for FakeDial {
    type Link = FakeLink;
    fn dial(&mut self, _: Patience) -> Result<(FakeLink, bool)> {
        let mut world = self.0.borrow_mut();
        let away = world.away;
        if away > 0 && world.random.one_in(away) {
            return Err(anyhow::anyhow!("nobody answers").context(NoWay));
        }
        world.apart = false;
        world.under_way.clear();
        let forgets = world.forgets;
        let forgot = world.random.one_in(forgets);
        if forgot {
            world.copy.fill(0);
        }
        Ok((FakeLink(self.0.clone()), !forgot))
    }
}

struct FakeFreezer(Shared);

impl Freezer for FakeFreezer {
    fn settle(&mut self) -> Result<()> {
        Ok(())
    }
    fn spare_memory(&self) -> Result<u64> {
        Ok(self.0.borrow().spare)
    }
    fn freeze(&mut self, _: Duration) -> Result<()> {
        let mut world = self.0.borrow_mut();
        assert!(!world.frozen);
        // A freeze waits for the writes that are under way.
        while !world.pending.is_empty() {
            world.finish(0);
        }
        world.frozen = true;
        world.at_freeze = world.disk.clone();
        if world.slow_freezes > 0 {
            world.slow_freezes -= 1;
            world.frozen = false;
        }
        Ok(())
    }
    fn held(&mut self) -> Result<bool> {
        Ok(self.0.borrow().frozen)
    }
    fn thaw(&mut self) -> Result<bool> {
        Ok(std::mem::replace(&mut self.0.borrow_mut().frozen, false))
    }
}

type FakeCopier = Copier<FakeDisk, FakeMarks, FakeDial>;

fn copier(world: &Shared) -> FakeCopier {
    let rules = Rules {
        sync_every: 7 * CHUNK as u64,
        small: 6 * CHUNK as u64,
        most_rounds: 6,
        most_left: 40 * CHUNK as u64,
        tries: 40,
        slowest_write: Duration::from_secs(5),
        ..Rules::default()
    };
    Copier::new(FakeDisk(world.clone(), Vec::new()), FakeMarks(world.clone()), FakeDial(world.clone()), rules).unwrap()
}

/// Several cuts of a busy server and then one that holds it, each of which has to be the disk at that moment.
fn move_it(world: &Shared) -> Result<()> {
    let mut copier = copier(world);
    let mut freezer = FakeFreezer(world.clone());
    copier.round(&mut |_, _| Ok(()))?;
    for _ in 0..4 {
        copier.cut(&mut freezer, false)?;
        {
            let world = world.borrow();
            assert!(!world.frozen, "the server is held after a cut");
            assert!(world.copy == world.at_freeze, "the cut is not the disk at the freeze");
        }
        for _ in 0..5 {
            copier.audit()?;
            copier.round(&mut |_, _| Ok(()))?;
            copier.audit()?;
        }
    }
    copier.cut(&mut freezer, true)?;
    let world = world.borrow();
    assert!(world.frozen, "the server is not held");
    assert!(world.copy == world.disk, "the last cut is not the disk");
    Ok(())
}

#[test]
fn every_cut_is_the_disk_at_one_moment() {
    let mut writes = 0;
    for seed in 0..300 {
        let world = World::new(seed);
        move_it(&world).unwrap();
        writes += world.borrow().writes;
    }
    assert!(writes > 10_000, "the server was hardly busy: {writes} writes");
}

#[test]
fn a_link_that_keeps_breaking_changes_nothing() {
    let mut breaks = 0;
    for seed in 0..300 {
        let world = World::new(seed);
        {
            let mut world = world.borrow_mut();
            world.breaks = 60;
            world.forgets = [0, 6][seed as usize % 2];
        }
        move_it(&world).unwrap();
        breaks += world.borrow().breaks_seen;
    }
    assert!(breaks > 500, "the link hardly broke: {breaks} times");
}

#[test]
fn a_write_that_is_never_marked_is_found() {
    let found = (0..60)
        .filter(|seed| {
            let world = World::new(*seed);
            let mut copier = copier(&world);
            copier.round(&mut |_, _| Ok(())).unwrap();
            world.borrow_mut().unmarked = 1;
            copier.rules.slowest_write = Duration::from_millis(5);
            // Goes over the whole disk a few times, as the write may land behind it.
            (0..12).any(|_| copier.audit().is_err_and(|why| why.to_string().contains("no write to it was seen")))
        })
        .count();
    assert!(found > 50, "found {found} of 60");
}

#[test]
fn a_write_during_the_freeze_is_never_let_through() {
    let world = World::new(5);
    let mut copier = copier(&world);
    copier.round(&mut |_, _| Ok(())).unwrap();
    {
        let mut world = world.borrow_mut();
        world.leaky = true;
        world.calm = 1;
        world.busy = 40;
    }
    for hold in [false, true] {
        let why = copier.cut(&mut FakeFreezer(world.clone()), hold).unwrap_err().to_string();
        assert!(why.contains("during the freeze") || why.contains("left to read"), "{why}");
        assert!(!world.borrow().frozen, "the server is held after a cut that failed");
    }
}

#[test]
fn a_cut_that_is_let_through_had_no_write_in_its_freeze() {
    let (mut good, mut tried_again) = (0, 0);
    for seed in 0..200 {
        let world = World::new(seed);
        let mut copier = copier(&world);
        copier.round(&mut |_, _| Ok(())).unwrap();
        {
            let mut world = world.borrow_mut();
            world.leaky = true;
            world.calm = 40;
        }
        if let Ok(cut) = copier.cut(&mut FakeFreezer(world.clone()), false) {
            let world = world.borrow();
            assert!(world.copy == world.at_freeze, "seed {seed}: the cut is not the disk at the freeze");
            good += 1;
            tried_again += u32::from(cut.tries > 1);
        }
    }
    assert!(good > 100 && tried_again > 20, "{good} good cuts, {tried_again} after another try");
}

#[test]
fn a_server_that_writes_a_lot_gets_its_cut_too() {
    let mut most = 0;
    for seed in 0..50 {
        let world = World::new(seed);
        let mut copier = copier(&world);
        copier.rules.most_left = CHUNK as u64;
        copier.round(&mut |_, _| Ok(())).unwrap();
        world.borrow_mut().calm = 1;
        world.borrow_mut().busy = 12;
        let cut = copier.cut(&mut FakeFreezer(world.clone()), false).unwrap();
        assert!(cut.tries == 1 || cut.why.contains("left to read"), "{cut:?}");
        most = most.max(cut.tries);
        let world = world.borrow();
        assert!(world.copy == world.at_freeze, "seed {seed}");
    }
    assert!((3..10).contains(&most), "{most} tries at the most");
}

#[test]
fn a_server_without_memory_to_spare_gets_its_cut_too() {
    let mut last = 0;
    for seed in 0..50 {
        let world = World::new(seed);
        let mut copier = copier(&world);
        world.borrow_mut().spare = 0;
        copier.rules.tries = 3;
        copier.round(&mut |_, _| Ok(())).unwrap();
        world.borrow_mut().calm = 1;
        world.borrow_mut().busy = 12;
        let cut = copier.cut(&mut FakeFreezer(world.clone()), false).unwrap();
        last += u32::from(cut.tries == 3);
        let world = world.borrow();
        assert!(world.copy == world.at_freeze, "seed {seed}");
        assert!(!world.frozen, "the server is held after a cut");
    }
    assert!(last > 20, "only {last} cuts needed the last try");
}

#[test]
fn a_server_that_writes_too_much_is_not_held_at_all() {
    let world = World::new(9);
    let mut copier = copier(&world);
    copier.round(&mut |_, _| Ok(())).unwrap();
    let usual = std::mem::replace(&mut copier.rules.longest_freeze, Duration::ZERO);
    copier.rules.long_freeze = Duration::ZERO;
    let why = copier.cut(&mut FakeFreezer(world.clone()), true).unwrap_err();
    assert!(why.is::<TooMuch>(), "{why:#}");
    assert!(world.borrow().at_freeze.is_empty() && !world.borrow().frozen, "it was held");
    // It is only told when there is time enough, and the copy is as good as before.
    copier.rules.longest_freeze = usual;
    copier.cut(&mut FakeFreezer(world.clone()), true).unwrap();
    let world = world.borrow();
    assert!(world.frozen && world.copy == world.disk);
}

#[test]
fn a_freeze_that_ran_out_is_tried_again() {
    let world = World::new(9);
    let mut copier = copier(&world);
    copier.round(&mut |_, _| Ok(())).unwrap();
    world.borrow_mut().slow_freezes = 2;
    let cut = copier.cut(&mut FakeFreezer(world.clone()), false).unwrap();
    assert!(cut.tries >= 3, "{cut:?}");
    let world = world.borrow();
    assert!(world.copy == world.at_freeze);
}

#[test]
fn a_server_that_was_let_go_is_never_said_to_be_held() {
    let (mut held, mut let_go) = (0, 0);
    for seed in 0..200 {
        let world = World::new(seed);
        let mut copier = copier(&world);
        copier.round(&mut |_, _| Ok(())).unwrap();
        // What the server writes once it is let go may stay in its memory for long, where no mark tells of it.
        world.borrow_mut().busy = 0;
        world.borrow_mut().patience = Some(1 + seed as u32 % 12);
        if copier.cut(&mut FakeFreezer(world.clone()), true).is_ok() {
            assert!(world.borrow().frozen, "seed {seed}: the server is said to be held, and is not");
            held += 1;
        } else {
            let_go += 1;
        }
    }
    assert!(held > 20 && let_go > 5, "held {held}, let go {let_go}");
}

#[test]
fn a_receiver_that_was_away_for_too_long_costs_a_try_and_not_the_copy() {
    let (mut gone, mut made) = (0, 0);
    for seed in 0..100 {
        let world = World::new(seed);
        let mut copier = copier(&world);
        world.borrow_mut().breaks = 60;
        world.borrow_mut().away = 2;
        for number in 0..12 {
            let last = number == 11;
            if last {
                world.borrow_mut().away = 0;
            }
            match copier.cut(&mut FakeFreezer(world.clone()), last) {
                Ok(_) => {
                    let world = world.borrow();
                    let then = if last { &world.disk } else { &world.at_freeze };
                    assert!(world.copy == *then, "seed {seed}, cut {number}: the copy is not the disk");
                    made += 1;
                }
                Err(why) => {
                    assert!(why.is::<NoWay>() && !last, "seed {seed}, cut {number}: {why:#}");
                    assert!(!world.borrow().frozen, "seed {seed}: the server is held after a cut that failed");
                    gone += 1;
                }
            }
        }
    }
    assert!(gone > 100 && made > 400, "gone {gone}, made {made}");
}

#[test]
fn a_copy_that_was_spoiled_is_never_passed_off_as_good() {
    let world = World::new(3);
    let mut copier = copier(&world);
    copier.round(&mut |_, _| Ok(())).unwrap();
    world.borrow_mut().spoils = 1;
    let why = copier.cut(&mut FakeFreezer(world.clone()), true).unwrap_err().to_string();
    assert!(why.contains("does not match"), "{why}");
    assert!(!world.borrow().frozen, "the server is held after a cut that failed");
}

#[test]
fn only_what_changed_is_sent_again() {
    let world = World::new(4);
    world.borrow_mut().busy = 0;
    let mut copier = copier(&world);
    let first = copier.round(&mut |_, _| Ok(())).unwrap();
    assert_eq!(first.marked, CHUNKS);
    assert!(first.sent < SIZE as u64, "blank chunks were sent");
    world.borrow_mut().mark(3 * CHUNK, CHUNK);
    let again = copier.round(&mut |_, _| Ok(())).unwrap();
    assert_eq!((again.marked, again.sent), (1, 0), "a chunk written with what it held was sent");
}

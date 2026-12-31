//! Writes the copy of a moving server's disk, and proves what it wrote.
//!
//! The copy is written past the memory of the machine this runs in. So what is read back for a cut comes from Virtax,
//! and a `disk copy` made after the cut has all of it.

pub mod joined;

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::fs::FileExt;
#[cfg(target_os = "linux")]
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use touchdown_wire::seal::{self, Key, Open, Seal};
use touchdown_wire::{self as wire, CHUNK, Hash, Kind, MOST_DATA, MoveId};

/// The disk of one move, which outlives the link that fills it.
pub struct Copy {
    id: MoveId,
    name: String,
    file: File,
    size: u64,
    hashes: Vec<Hash>,
    /// Whether each chunk was written since the last cut, and so has to be read back at the next.
    unread: Vec<bool>,
    pages: Pages,
}

impl Copy {
    /// Takes the disk, and leaves it blank: a new disk on Virtax comes with a filesystem on it.
    fn new(id: MoveId, name: &str, size: u64) -> Result<Self> {
        let path = find(name)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // Of a disk, `O_EXCL` is refused when anything uses it, such as a filesystem mounted from it.
            options.custom_flags(libc::O_DIRECT | libc::O_EXCL);
        }
        let file = options.open(&path).with_context(|| format!("opening {}", path.display()))?;
        let room = io::Seek::seek(&mut &file, io::SeekFrom::End(0))?;
        ensure!(room >= size, "the disk {name} has {room} bytes, and the server's has {size}");
        blank(&file, 0, room)?;
        file.sync_all().map_err(broken_disk)?;
        Ok(Self {
            id,
            name: name.to_owned(),
            file,
            size,
            hashes: wire::blank_hashes(size),
            // A blank disk is read back too.
            unread: vec![true; wire::chunks(size) as usize],
            pages: Pages::new(MOST_DATA),
        })
    }

    fn write(&mut self, first: u64, length: usize, from: &mut impl Read) -> Result<()> {
        // Whole chunks, but for the last of the disk, as each has one hash.
        let count = length.div_ceil(CHUNK) as u64;
        let fits = first.checked_add(count).is_some_and(|end| end <= wire::chunks(self.size));
        ensure!(
            count > 0 && fits && wire::length(self.size, first, count) == length as u64,
            "{length} bytes at chunk {first} do not fit on the disk"
        );
        let bytes = &mut self.pages.bytes()[..length];
        from.read_exact(bytes)?;
        self.file.write_all_at(bytes, first * CHUNK as u64).map_err(broken_disk)?;
        for (chunk, bytes) in (first as usize..).zip(bytes.chunks(CHUNK)) {
            self.hashes[chunk] = wire::hash(bytes);
            self.unread[chunk] = true;
        }
        Ok(())
    }

    fn write_blank(&mut self, first: u64, count: u64) -> Result<()> {
        let chunks = wire::chunks(self.size);
        ensure!(
            first.checked_add(count).is_some_and(|end| end <= chunks) && count > 0,
            "{count} blank chunks at chunk {first} do not fit on the disk"
        );
        let length = wire::length(self.size, first, count);
        blank(&self.file, first * CHUNK as u64, length)?;
        let zeros = [0; CHUNK];
        for chunk in first..first + count {
            self.hashes[chunk as usize] = wire::hash(&zeros[..wire::length(self.size, chunk, 1) as usize]);
            self.unread[chunk as usize] = true;
        }
        Ok(())
    }

    /// Reads back all that was written since the last cut, and answers the hash of the whole copy.
    fn read_back(&mut self) -> Result<Hash> {
        let chunks = self.unread.len();
        let mut first = 0;
        while first < chunks {
            if !self.unread[first] {
                first += 1;
                continue;
            }
            let most = (first + MOST_DATA / CHUNK).min(chunks);
            let end = (first..most).find(|chunk| !self.unread[*chunk]).unwrap_or(most);
            let length = wire::length(self.size, first as u64, (end - first) as u64) as usize;
            let bytes = &mut self.pages.bytes()[..length];
            self.file.read_exact_at(bytes, (first * CHUNK) as u64).map_err(broken_disk)?;
            for (chunk, bytes) in (first..).zip(bytes.chunks(CHUNK)) {
                ensure!(
                    wire::hash(bytes) == self.hashes[chunk],
                    "the disk gave back something else than was written to it, at chunk {chunk}"
                );
            }
            first = end;
        }
        self.unread.fill(false);
        Ok(wire::hash_of_hashes(&self.hashes))
    }
}

/// How long someone may take to show that they hold the key.
const PATIENCE: Duration = Duration::from_secs(5);
/// How often this side says that it is there.
const BEAT: Duration = Duration::from_secs(1);

/// A link from one who holds the key of the move.
pub struct Link {
    stream: TcpStream,
    from: Open<BufReader<Hurried>>,
    to: Arc<Voice>,
}

/// What this side says, which two threads do.
struct Voice(Mutex<Seal<TcpStream>>);

impl Voice {
    fn say(&self, kind: Kind, a: u64, bytes: &[u8]) -> io::Result<()> {
        let mut to = self.0.lock().unwrap();
        wire::write(&mut *to, kind, a, 0, bytes)?;
        to.flush()
    }

    /// Says from now on that this side is there, until the link is gone. It also has to do so while a large disk is read
    /// back, and while the link before this one is not done yet.
    fn beat(self: &Arc<Self>) {
        let voice = Arc::downgrade(self);
        thread::spawn(move || {
            loop {
                thread::sleep(BEAT);
                let Some(voice) = voice.upgrade() else { return };
                if voice.say(Kind::Here, 0, &[]).is_err() {
                    return;
                }
            }
        });
    }
}

/// Reads until a time, if there is one, however little comes at once: a stranger may send a byte now and then to keep
/// others waiting.
pub struct Hurried {
    stream: TcpStream,
    until: Option<Instant>,
}

impl Read for Hurried {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if let Some(until) = self.until {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(left))?;
        }
        self.stream.read(bytes)
    }
}

/// What the agent wants, which its key tells.
pub enum Caller {
    /// To send the disk.
    Disk(Link),
    /// To speak with the new server, whose database is to follow.
    Database(Open<BufReader<Hurried>>, Seal<TcpStream>),
}

impl Caller {
    /// Finds out whether who is there holds a key of the move, which is an error if not. The second one only counts where
    /// databases may `follow`.
    pub fn answer(stream: TcpStream, key: &Key, follow: bool) -> io::Result<Self> {
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(PATIENCE))?;
        let from = Hurried { stream: stream.try_clone()?, until: Some(Instant::now() + PATIENCE) };
        let from = BufReader::with_capacity(256 << 10, from);
        let keys = [*key, wire::follow::key(key)];
        let (which, mut from, to) = seal::answer_one_of(from, stream.try_clone()?, &keys[..1 + usize::from(follow)])?;
        from.get_mut().get_mut().until = None;
        stream.set_read_timeout(None)?;
        stream.set_write_timeout(None)?;
        if which == 1 {
            return Ok(Self::Database(from, to));
        }
        let to = Arc::new(Voice(Mutex::new(to)));
        to.beat();
        Ok(Self::Disk(Link { stream, from, to }))
    }
}

impl Link {
    /// Lets the agent in that sends the disk.
    pub fn answer(stream: TcpStream, key: &Key) -> io::Result<Self> {
        match Caller::answer(stream, key, false)? {
            Caller::Disk(link) => Ok(link),
            Caller::Database(..) => Err(io::ErrorKind::PermissionDenied.into()),
        }
    }

    /// With this, another thread can end the link.
    pub fn stream(&self) -> io::Result<TcpStream> {
        self.stream.try_clone()
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// Serves one link until it breaks or ends. What it filled stays in `copy`, for the next link of the same move.
pub fn serve(mut link: Link, copy: &mut Option<Copy>) -> Result<()> {
    let Link { stream, from, to } = &mut link;
    let served = answer(from, to, copy);
    // Only when it was the link that broke does the copy hold what this program knows of it.
    if let Err(why) = &served
        && why.downcast_ref::<io::Error>().is_none_or(|why| why.kind() == io::ErrorKind::InvalidData)
    {
        *copy = None;
        let why = format!("{why:#}");
        let _ = to.say(Kind::Failed, 0, why.as_bytes());
        // The agent may still be sending. Ending the link before all that is read would take the reason back with it.
        let until = Instant::now() + Duration::from_secs(10);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut rest = vec![0; 256 << 10];
        while Instant::now() < until && matches!(from.read(&mut rest), Ok(1..)) {}
    }
    served
}

fn answer(from: &mut impl Read, to: &Voice, copy: &mut Option<Copy>) -> Result<()> {
    let hello = wire::read_head(from)?;
    ensure!(hello.kind == Kind::Hello, "the first message was not a greeting");
    let mut bytes = vec![0; hello.bytes as usize];
    from.read_exact(&mut bytes)?;
    ensure!(
        hello.b == wire::VERSION,
        "the agent speaks version {} and this receiver version {}",
        hello.b,
        wire::VERSION
    );
    let (id, name) = bytes.split_first_chunk::<16>().context("a greeting without a move")?;
    let name = std::str::from_utf8(name)?;
    ensure!(hello.a > 0, "a disk of no size");
    let known = copy.as_ref().is_some_and(|copy| copy.id == *id && copy.name == name && copy.size == hello.a);
    if !known {
        // Lets go of the old one first, as it may be the same disk.
        *copy = None;
        // Said in words, as none of what can go wrong here is the link's fault.
        *copy = Some(Copy::new(*id, name, hello.a).map_err(|why| anyhow!("{why:#}"))?);
    }
    let copy = copy.as_mut().context("no disk")?;
    to.say(Kind::Welcome, known.into(), &[])?;

    loop {
        let head = match wire::read_head(from) {
            Err(why) if why.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            head => head?,
        };
        match head.kind {
            Kind::Data => copy.write(head.a, head.bytes as usize, from)?,
            Kind::Blank => copy.write_blank(head.a, head.b)?,
            Kind::Sync => {
                copy.file.sync_all().map_err(broken_disk)?;
                to.say(Kind::Synced, head.a, &[])?;
            }
            Kind::Cut => {
                let began = Instant::now();
                copy.file.sync_all().map_err(broken_disk)?;
                let hash = copy.read_back()?;
                eprintln!("cut {} read back in {:.2} s", head.a, began.elapsed().as_secs_f32());
                to.say(Kind::CutDone, head.a, &hash)?;
            }
            other => bail!("a message the agent does not send: {other:?}"),
        }
    }
}

/// No longer an `io::Error`, which stands for a broken link. After an error the kernel may take what it could not write
/// as written, so the copy cannot be trusted any more.
fn broken_disk(why: io::Error) -> anyhow::Error {
    anyhow!("the disk of the copy: {why}")
}

/// The disk that Virtax gave this machine under `name`. A path is taken as it is, for trying things out.
fn find(name: &str) -> Result<PathBuf> {
    if name.starts_with('/') {
        return Ok(name.into());
    }
    for disk in fs::read_dir("/sys/block")?.flatten() {
        let serial = fs::read_to_string(disk.path().join("serial")).unwrap_or_default();
        if serial.trim() == name {
            return Ok(Path::new("/dev").join(disk.file_name()));
        }
    }
    bail!("this machine has no disk called {name}")
}

/// Makes `length` bytes from `at` on read as blank, without writing them one by one where the disk can do that.
fn blank(file: &File, at: u64, length: u64) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        const BLKZEROOUT: libc::c_ulong = 0x127f;
        let range = [at, length];
        if file.metadata().map_err(broken_disk)?.file_type().is_block_device() {
            // SAFETY: this call reads two numbers, which live across it.
            if unsafe { libc::ioctl(file.as_raw_fd(), BLKZEROOUT as _, range.as_ptr()) } != 0 {
                return Err(broken_disk(io::Error::last_os_error()));
            }
            return Ok(());
        }
        // A file, for trying things out.
        let hole = libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE;
        // SAFETY: no memory of ours is involved.
        if unsafe { libc::fallocate(file.as_raw_fd(), hole, at as i64, length as i64) } == 0 {
            return Ok(());
        }
    }
    let mut pages = Pages::new(MOST_DATA);
    let mut done = 0;
    while done < length {
        let some = (length - done).min(MOST_DATA as u64);
        file.write_all_at(&pages.bytes()[..some as usize], at + done).map_err(broken_disk)?;
        done += some;
    }
    Ok(())
}

/// Memory that starts at a page, as writing past the machine's memory needs it.
struct Pages(Box<[Page]>);

#[repr(C, align(4096))]
#[derive(Clone, Copy)]
struct Page([u8; 4096]);

impl Pages {
    fn new(bytes: usize) -> Self {
        Self(vec![Page([0; 4096]); bytes.div_ceil(4096)].into())
    }
    fn bytes(&mut self) -> &mut [u8] {
        let length = self.0.len() * 4096;
        // SAFETY: the pages are plain bytes, one after the other, and borrowed for as long as the answer is.
        unsafe { std::slice::from_raw_parts_mut(self.0.as_mut_ptr().cast(), length) }
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    const KEY: Key = [3; 32];

    /// Both ends of a link.
    fn linked() -> ((Open<TcpStream>, Seal<TcpStream>), Link) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let there = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (here, _) = listener.accept().unwrap();
        let answers = thread::spawn(move || Link::answer(here, &KEY));
        (seal::call(there.try_clone().unwrap(), there, &KEY).unwrap(), answers.join().unwrap().unwrap())
    }

    /// Says `messages` to a receiver that holds `copy`, and answers what it says after its welcome.
    fn tell(copy: &mut Option<Copy>, name: &str, messages: &[(Kind, u64, u64, Vec<u8>)]) -> Vec<(Kind, Vec<u8>)> {
        let ((mut from, mut to), link) = linked();
        let hello = [&[1; 16], name.as_bytes()].concat();
        let messages = messages.to_vec();
        let agent = thread::spawn(move || {
            let mut heard = Vec::new();
            let _ = wire::write(&mut to, Kind::Hello, 4 * CHUNK as u64, wire::VERSION, &hello);
            for (kind, a, b, bytes) in &messages {
                let _ = wire::write(&mut to, *kind, *a, *b, bytes);
            }
            let _ = to.flush();
            let _ = to.get_ref().shutdown(Shutdown::Write);
            while let Ok(head) = wire::read_head(&mut from) {
                let mut bytes = vec![0; head.bytes as usize];
                from.read_exact(&mut bytes).unwrap();
                if head.kind != Kind::Here {
                    heard.push((head.kind, bytes));
                }
            }
            heard
        });
        let _ = serve(link, copy);
        agent.join().unwrap().split_off(1)
    }

    fn file(name: &str) -> String {
        let path = std::env::temp_dir().join(format!("touchdown-{name}-{}", std::process::id()));
        fs::write(&path, vec![9; 5 * CHUNK]).unwrap();
        path.display().to_string()
    }

    #[test]
    fn a_disk_that_fails_ends_the_move_and_is_not_trusted_again() {
        let name = file("fails");
        let mut copy = None;
        assert_eq!(tell(&mut copy, &name, &[(Kind::Sync, 1, 0, vec![])]), [(Kind::Synced, vec![])]);
        // From here on writing to it fails, as to a disk that broke.
        copy.as_mut().unwrap().file = File::open(&name).unwrap();
        let heard = tell(&mut copy, &name, &[(Kind::Data, 0, 0, vec![1; CHUNK]), (Kind::Sync, 2, 0, vec![])]);
        assert_eq!(heard.len(), 1, "something was confirmed: {heard:?}");
        assert_eq!(heard[0].0, Kind::Failed);
        assert!(copy.is_none(), "the copy is still trusted");
        fs::remove_file(name).unwrap();
    }

    #[test]
    fn a_disk_that_is_not_there_is_said_to_be_so() {
        let ((mut from, mut to), link) = linked();
        let hello = [&[1; 16], &b"/nowhere/at/all"[..]].concat();
        wire::write(&mut to, Kind::Hello, 4 * CHUNK as u64, wire::VERSION, &hello).unwrap();
        to.flush().unwrap();
        to.get_ref().shutdown(Shutdown::Write).unwrap();
        assert!(serve(link, &mut None).is_err());
        assert_eq!(wire::read_head(&mut from).unwrap().kind, Kind::Failed);
    }

    #[test]
    fn it_says_that_it_is_there_from_before_it_is_served_until_the_end() {
        let ((mut from, to), link) = linked();
        let began = Instant::now();
        for _ in 0..2 {
            assert_eq!(wire::read_head(&mut from).unwrap().kind, Kind::Here);
        }
        assert!(began.elapsed() > BEAT, "it said so twice in {:?}", began.elapsed());
        drop(link);
        assert!(wire::read_head(&mut from).is_err(), "it still says so when the link is gone");
        drop(to);
    }

    #[test]
    fn what_does_not_fit_is_refused() {
        let name = file("fits");
        for (first, length) in
            [(4, CHUNK), (3, 2 * CHUNK), (0, 512), (u64::MAX, CHUNK), (u64::MAX / CHUNK as u64 + 1, CHUNK)]
        {
            let heard = tell(&mut None, &name, &[(Kind::Data, first, 0, vec![1; length])]);
            assert!(matches!(heard[..], [(Kind::Failed, _)]), "{length} bytes at {first}: {heard:?}");
        }
        for (first, count) in [(4, 1), (0, 5), (1, u64::MAX), (0, 0)] {
            let heard = tell(&mut None, &name, &[(Kind::Blank, first, count, vec![])]);
            assert!(matches!(heard[..], [(Kind::Failed, _)]), "{count} blank at {first}: {heard:?}");
        }
        assert!(fs::read(&name).unwrap()[..4 * CHUNK].iter().all(|byte| *byte == 0));
        fs::remove_file(name).unwrap();
    }
}

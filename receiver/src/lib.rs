//! Writes the copy of a moving server's disk, and proves what it wrote.
//!
//! The copy is written past the memory of the machine this runs in. So what is read back for a cut comes from Virtax,
//! and a `disk copy` made after the cut has all of it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::FileExt;
#[cfg(target_os = "linux")]
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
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
        ensure!(
            length > 0 && first * CHUNK as u64 + length as u64 <= self.size && length.is_multiple_of(512),
            "{length} bytes at chunk {first} do not fit on the disk"
        );
        let bytes = &mut self.pages.bytes()[..length];
        from.read_exact(bytes)?;
        self.file.write_all_at(bytes, first * CHUNK as u64)?;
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
        for chunk in first..first + count {
            let zeros = [0; CHUNK];
            self.hashes[chunk as usize] =
                wire::hash(&zeros[..wire::length(self.size, chunk, 1) as usize]);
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
            self.file.read_exact_at(bytes, (first * CHUNK) as u64)?;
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

/// Serves one link until it breaks or ends. What it filled stays in `copy`, for the next link of the same move.
pub fn serve(link: &TcpStream, copy: &mut Option<Copy>) -> Result<()> {
    let mut from = BufReader::with_capacity(256 << 10, link);
    let mut to = BufWriter::new(link);
    let served = answer(&mut from, &mut to, copy);
    // A link that broke cannot be told that it did.
    if let Err(why) = &served
        && why.downcast_ref::<io::Error>().is_none_or(|why| why.kind() == io::ErrorKind::InvalidData)
    {
        let why = format!("{why:#}");
        let _ = wire::write(&mut to, Kind::Failed, 0, 0, why.as_bytes()).and_then(|()| to.flush());
    }
    served
}

fn answer(from: &mut impl Read, to: &mut impl Write, copy: &mut Option<Copy>) -> Result<()> {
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
        *copy = Some(Copy::new(*id, name, hello.a)?);
    }
    let copy = copy.as_mut().context("no disk")?;
    wire::write(to, Kind::Welcome, known.into(), 0, &[])?;
    to.flush()?;

    loop {
        let head = match wire::read_head(from) {
            Err(why) if why.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            head => head?,
        };
        match head.kind {
            Kind::Data => copy.write(head.a, head.bytes as usize, from)?,
            Kind::Blank => copy.write_blank(head.a, head.b)?,
            Kind::Sync => {
                copy.file.sync_all()?;
                wire::write(to, Kind::Synced, head.a, 0, &[])?;
                to.flush()?;
            }
            Kind::Cut => {
                let began = Instant::now();
                copy.file.sync_all()?;
                let hash = copy.read_back()?;
                eprintln!("cut {} read back in {:.2} s", head.a, began.elapsed().as_secs_f32());
                wire::write(to, Kind::CutDone, head.a, 0, &hash)?;
                to.flush()?;
            }
            other => bail!("a message the agent does not send: {other:?}"),
        }
    }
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
        if file.metadata()?.file_type().is_block_device() {
            // SAFETY: this call reads two numbers, which live across it.
            if unsafe { libc::ioctl(file.as_raw_fd(), BLKZEROOUT as _, range.as_ptr()) } != 0 {
                return Err(io::Error::last_os_error()).context("blanking the disk");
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
        file.write_all_at(&pages.bytes()[..some as usize], at + done)?;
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

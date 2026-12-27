//! The old server as Linux shows it: which disk to copy, what is mounted from it, and whether it can be copied safely.

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use touchdown_wire::mapper::{Table, Volume};
use touchdown_wire::{self as wire, CHUNK, MOST_DATA};

use crate::copier::Disk;

/// How the kernel keeps a device's number, which is not how it hands it to programs.
pub fn kernel_number((major, minor): (u32, u32)) -> u32 {
    major << 20 | minor
}

/// A part of a filesystem that lies on the disk in one piece. All in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub at: u64,
    pub length: u64,
    pub on_disk: u64,
}

#[derive(Clone, Debug)]
pub struct Mount {
    pub at: PathBuf,
    pub kind: String,
    /// Where the filesystem is on the disk. In more than one piece only when it is on a volume of LVM.
    pub pieces: Vec<Piece>,
    /// Whether the kernel can hold its writes.
    pub freezes: bool,
}

impl Mount {
    /// Where on the disk a byte of the filesystem is.
    fn on_disk(&self, byte: u64) -> Option<u64> {
        let piece = self.pieces.iter().find(|piece| (piece.at..piece.at + piece.length).contains(&byte))?;
        Some(piece.on_disk + byte - piece.at)
    }
}

#[derive(Clone, Debug)]
pub struct Server {
    /// The whole disk, such as `sda`.
    pub name: String,
    pub number: (u32, u32),
    pub size: u64,
    /// What is mounted from the disk, in the order to freeze: what is mounted inside another comes first.
    pub mounts: Vec<Mount>,
    /// The volumes of LVM on the disk.
    pub volumes: Vec<Volume>,
    /// Swap in use on the disk, which a freeze does not hold back.
    pub swaps: Vec<String>,
}

impl Server {
    /// Finds the disk behind `path`, which is a disk, a partition, or any file on one. Refuses a disk on which writes
    /// could go unseen, and says why.
    pub fn find(path: &Path) -> Result<Self> {
        let at = fs::metadata(path).with_context(|| path.display().to_string())?;
        let is_device = at.mode() & libc::S_IFMT == libc::S_IFBLK;
        let number = if is_device { at.rdev() } else { at.dev() };
        let number = (libc::major(number), libc::minor(number));
        let block = block(number).with_context(|| {
            format!("{} is not on a disk that can be copied: only partitions and volumes of LVM can", path.display())
        })?;
        let (disk, _) = place(&block)?;
        let name = name(&disk);
        ensure!(!disk.join("md").exists(), "{name} is a software RAID, which is not supported yet");
        let volumes = volumes(&disk)?;
        // Requests to a disk with several paths carry the number of the path, and not of the disk.
        let paths = fs::read_dir(disk.join("multipath")).map_or(0, |all| all.count());
        ensure!(paths < 2, "{name} is reached over {paths} paths, which is not supported yet");
        let zoned = fs::read_to_string(disk.join("queue/zoned")).unwrap_or_default();
        ensure!(matches!(zoned.trim(), "" | "none"), "{name} is a zoned disk, which is not supported yet");

        let number = numbers(&fs::read_to_string(disk.join("dev"))?)?;
        let mounts = mounts(&disk, &fs::read_to_string("/proc/self/mountinfo")?)?;
        let swaps = fs::read_to_string("/proc/swaps")?
            .lines()
            .skip(1)
            .filter_map(|line| line.split_whitespace().next())
            .filter(|swap| {
                fs::metadata(swap).is_ok_and(|at| {
                    let is_device = at.mode() & libc::S_IFMT == libc::S_IFBLK;
                    let number = if is_device { at.rdev() } else { at.dev() };
                    self::block((libc::major(number), libc::minor(number)))
                        .and_then(|block| place(&block))
                        .is_ok_and(|(of, _)| of == disk)
                })
            })
            .map(str::to_owned)
            .collect();
        Ok(Self { size: read_number(&disk.join("size"))? * 512, name, number, mounts, volumes, swaps })
    }

    /// Fails when something came to use the disk since it was found, which the agent would neither freeze nor write out.
    /// And when a volume is no longer where it was: what it left behind can still look like a whole filesystem.
    pub fn is_as_it_was(&self) -> Result<()> {
        let now = Self::find(&self.device())?;
        ensure!(
            now.volumes == self.volumes,
            "the volumes of LVM changed while the disk was copied; undo that, or start again"
        );
        let new =
            |mount: &&Mount| self.mounts.iter().all(|old| (&old.pieces, old.freezes) != (&mount.pieces, mount.freezes));
        if let Some(mount) = now.mounts.iter().find(new) {
            bail!("{} was mounted while the disk was copied; start again", mount.at.display());
        }
        ensure!(
            now.swaps.is_empty() && now.size == self.size,
            "swap was turned on, or the disk resized, while it was copied; start again"
        );
        Ok(())
    }

    /// Whether what is written to `file` goes to this disk.
    pub fn has(&self, file: &impl AsRawFd) -> Result<bool> {
        // SAFETY: plain numbers, for which nought is a value.
        let mut at: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: filled in by this call.
        if unsafe { libc::fstat(file.as_raw_fd(), &raw mut at) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        if at.st_mode & libc::S_IFMT != libc::S_IFREG {
            return Ok(false);
        }
        let Ok(block) = block((libc::major(at.st_dev), libc::minor(at.st_dev))) else {
            return Ok(false);
        };
        let disk = self::block(self.number)?;
        Ok(place(&block).is_ok_and(|(of, _)| of == disk))
    }

    pub fn device(&self) -> PathBuf {
        Path::new("/dev").join(&self.name)
    }
}

fn block((major, minor): (u32, u32)) -> Result<PathBuf> {
    Ok(fs::canonicalize(format!("/sys/dev/block/{major}:{minor}"))?)
}

fn whole(block: &Path) -> Result<PathBuf> {
    Ok(if block.join("partition").exists() {
        block.parent().context("a partition without a disk")?.to_owned()
    } else {
        block.to_owned()
    })
}

/// The disk that a device is on, and where on it.
fn place(block: &Path) -> Result<(PathBuf, Vec<Piece>)> {
    if !block.join("dm").exists() {
        let disk = whole(block)?;
        let on_disk = if disk == block { 0 } else { read_number(&block.join("start"))? * 512 };
        return Ok((disk, vec![Piece { at: 0, length: read_number(&block.join("size"))? * 512, on_disk }]));
    }
    let (disk, volume) = volume(block)?;
    let pieces = volume.pieces.iter().map(|piece| {
        let starts = start(&disk, piece.partition)?;
        Ok(Piece { at: piece.at * 512, length: piece.length * 512, on_disk: (starts + piece.from) * 512 })
    });
    let pieces = pieces.collect::<Result<_>>()?;
    Ok((disk, pieces))
}

fn volume(block: &Path) -> Result<(PathBuf, Volume)> {
    let table = Table::of(numbers(&fs::read_to_string(block.join("dev"))?)?);
    let table = table.with_context(|| format!("asking the kernel what {} is made of", name(block)))?;
    table.volume().map_err(anyhow::Error::msg)
}

/// Where a partition of the disk starts, in sectors.
fn start(disk: &Path, partition: u32) -> Result<u64> {
    let parts = fs::read_dir(disk)?.flatten().map(|entry| entry.path());
    let mut its = parts.filter(|part| read_number(&part.join("partition")).is_ok_and(|of| of == u64::from(partition)));
    read_number(&its.next().with_context(|| format!("there is no partition {partition}"))?.join("start"))
}

/// The volumes of LVM on a disk. Fails when something else is made out of a part of it.
fn volumes(disk: &Path) -> Result<Vec<Volume>> {
    let holders = |of: &Path| -> Vec<PathBuf> {
        let all = fs::read_dir(of.join("holders")).into_iter().flatten().flatten();
        all.filter_map(|holder| fs::canonicalize(holder.path()).ok()).collect()
    };
    let parts = fs::read_dir(disk)?.flatten().map(|entry| entry.path());
    let mut held: Vec<PathBuf> = parts.chain([disk.to_owned()]).flat_map(|part| holders(&part)).collect();
    held.sort();
    held.dedup();
    let mut found = Vec::new();
    for holder in held {
        let used = || format!("part of {} is used by {}", name(disk), name(&holder));
        ensure!(holder.join("dm").exists(), "{}: software RAID and the like are not supported yet", used());
        let (_, plain) = volume(&holder).with_context(used)?;
        // A snapshot, an encrypted disk and the like, which say best themselves what they are.
        if let Some(other) = holders(&holder).first() {
            volume(other)?;
            bail!("{} is made out of the volume {}, which is not supported yet", name(other), plain.name);
        }
        found.push(plain);
    }
    found.sort_by(|one, other| one.name.cmp(&other.name));
    Ok(found)
}

fn name(block: &Path) -> String {
    // The kernel writes a slash in a disk's name as an exclamation mark.
    block.file_name().unwrap_or_default().to_string_lossy().replace('!', "/")
}

fn read_number(path: &Path) -> Result<u64> {
    let text = fs::read_to_string(path).with_context(|| path.display().to_string())?;
    Ok(text.trim().parse()?)
}

/// How much memory the server could give without missing it, in bytes.
pub fn free_memory() -> Result<u64> {
    let all = fs::read_to_string("/proc/meminfo")?;
    let line = all.lines().find_map(|line| line.strip_prefix("MemAvailable:")).context("/proc/meminfo")?;
    Ok(line.trim().trim_end_matches(" kB").parse::<u64>()? << 10)
}

fn numbers(text: &str) -> Result<(u32, u32)> {
    let (major, minor) = text.trim().split_once(':').context("a device without a number")?;
    Ok((major.parse()?, minor.parse()?))
}

fn mounts(disk: &Path, info: &str) -> Result<Vec<Mount>> {
    let mut found: Vec<(PathBuf, Mount)> = Vec::new();
    for line in info.lines() {
        let (before, after) = line.split_once(" - ").context("/proc/self/mountinfo")?;
        let before: Vec<&str> = before.split(' ').collect();
        let Ok(block) = block(numbers(before[2])?) else {
            // Some have no device of their own, such as btrfs, and are only known by where they came from.
            let mut after = after.split(' ');
            let (kind, from) = (after.next().unwrap_or_default(), after.next().unwrap_or_default());
            let at = fs::metadata(unescape(from)).ok().filter(|at| at.mode() & libc::S_IFMT == libc::S_IFBLK);
            let from = at.and_then(|at| self::block((libc::major(at.rdev()), libc::minor(at.rdev()))).ok());
            ensure!(
                from.is_none_or(|from| place(&from).map_or(true, |(from, _)| from != disk)),
                "{} is {kind}, which is not supported yet",
                unescape(before[4])
            );
            continue;
        };
        // What the kernel mapped in a way that is not known here is on another disk, as this one was looked at.
        let Some((_, pieces)) = place(&block).ok().filter(|(of, _)| of == disk) else {
            continue;
        };
        // The same filesystem may be mounted in several places, and is frozen once.
        if found.iter().any(|(of, _)| *of == block) {
            continue;
        }
        let kind = after.split(' ').next().unwrap_or_default().to_owned();
        found.push((
            block,
            Mount {
                at: unescape(before[4]).into(),
                freezes: matches!(kind.as_str(), "ext2" | "ext3" | "ext4" | "xfs" | "f2fs"),
                kind,
                pieces,
            },
        ));
    }
    let mut mounts: Vec<Mount> = found.into_iter().map(|(_, mount)| mount).collect();
    mounts.sort_by_key(|mount| std::cmp::Reverse(mount.at.components().count()));
    Ok(mounts)
}

/// Spaces and the like are written as three octal digits.
fn unescape(path: &str) -> String {
    let mut parts = path.split('\\');
    let mut whole = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        match part.get(..3).and_then(|digits| u8::from_str_radix(digits, 8).ok()) {
            Some(byte) => {
                whole.push(byte as char);
                whole.push_str(&part[3..]);
            }
            None => {
                whole.push('\\');
                whole.push_str(part);
            }
        }
    }
    whole
}

/// Memory that the disk can write to without a copy in between: it has to start at a page.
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

/// The server's disk, read past the kernel's memory of it, as only the disk itself has what all partitions wrote.
pub struct Device {
    file: File,
    size: u64,
    pages: Pages,
}

impl Device {
    pub fn open(server: &Server) -> Result<Self> {
        let path = server.device();
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECT)
            .open(&path)
            .with_context(|| format!("opening {}; is this run as root?", path.display()))?;
        Ok(Self { file, size: server.size, pages: Pages::new(MOST_DATA) })
    }
}

impl Disk for Device {
    fn size(&self) -> u64 {
        self.size
    }
    fn read(&mut self, first: u64, count: u64) -> io::Result<&[u8]> {
        let length = wire::length(self.size, first, count) as usize;
        let into = &mut self.pages.bytes()[..length];
        self.file.read_exact_at(into, first * CHUNK as u64)?;
        Ok(into)
    }
}

/// Where on the disk the first bytes of a file are, by asking its filesystem.
pub fn place_on_disk(file: &File, mount: &Mount) -> Result<u64> {
    #[repr(C)]
    #[derive(Default)]
    struct Extent {
        logical: u64,
        physical: u64,
        length: u64,
        reserved: [u64; 2],
        flags: u32,
        more_reserved: [u32; 3],
    }
    #[repr(C)]
    #[derive(Default)]
    struct Map {
        start: u64,
        length: u64,
        flags: u32,
        mapped: u32,
        extents: u32,
        reserved: u32,
        extent: Extent,
    }
    const FS_IOC_FIEMAP: libc::c_ulong = 0xC020_660B;
    /// The place is not known, not settled yet, or the bytes are not there as they are.
    const NOT_PLAIN: u32 = 0x2 | 0x4 | 0x8 | 0x80 | 0x100 | 0x200;
    let mut map = Map {
        length: 4096,
        flags: 1, // write the file out first
        extents: 1,
        ..Map::default()
    };
    ioctl(file.as_raw_fd(), FS_IOC_FIEMAP, (&raw mut map).cast()).context("asking the filesystem where a file is")?;
    ensure!(
        map.mapped == 1 && map.extent.flags & NOT_PLAIN == 0 && map.extent.logical == 0,
        "the filesystem at {} does not say where a file is",
        mount.at.display()
    );
    mount.on_disk(map.extent.physical).context("the filesystem says that a file is outside of it")
}

pub fn ioctl(of: RawFd, what: libc::c_ulong, with: *mut libc::c_void) -> io::Result<()> {
    // SAFETY: each caller gives what this call takes, for as long as it runs.
    match unsafe { libc::ioctl(of, what as _, with) } {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Writes out what waits in memory for one filesystem.
pub fn sync_filesystem(at: &File) -> io::Result<()> {
    // SAFETY: the file is open.
    match unsafe { libc::syncfs(at.as_raw_fd()) } {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// A file with no name, on the filesystem at `mount`, written past the kernel's memory. Nothing of it is left behind.
pub fn scratch_file(mount: &Mount) -> Result<File> {
    let at = CString::new(mount.at.as_os_str().as_bytes())?;
    OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_TMPFILE | libc::O_DIRECT)
        .mode(0o600)
        .open(Path::new(std::ffi::OsStr::from_bytes(at.as_bytes())))
        .with_context(|| format!("making a scratch file at {}", mount.at.display()))
}

pub fn write_page(file: &File, byte: u8) -> io::Result<()> {
    let mut page = Pages::new(4096);
    page.bytes().fill(byte);
    file.write_all_at(page.bytes(), 0)?;
    file.sync_data()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_with_a_space_is_read_right() {
        assert_eq!(unescape("/mnt/my\\040disk\\134x"), "/mnt/my disk\\x");
        assert_eq!(unescape("/srv"), "/srv");
    }

    #[test]
    fn a_filesystem_in_two_pieces_is_found_on_the_disk() {
        let pieces =
            vec![Piece { at: 0, length: 4096, on_disk: 1 << 20 }, Piece { at: 4096, length: 8192, on_disk: 9 << 20 }];
        let mount = Mount { at: "/".into(), kind: "ext4".into(), pieces, freezes: true };
        assert_eq!(mount.on_disk(4095), Some((1 << 20) + 4095));
        assert_eq!(mount.on_disk(4096), Some(9 << 20));
        assert_eq!(mount.on_disk(12287), Some((9 << 20) + 8191));
        assert_eq!(mount.on_disk(12288), None);
    }

    #[test]
    fn numbers_are_as_the_kernel_has_them() {
        assert_eq!(kernel_number((8, 1)), 0x80_0001);
        assert_eq!(numbers("259:3\n").unwrap(), (259, 3));
    }
}

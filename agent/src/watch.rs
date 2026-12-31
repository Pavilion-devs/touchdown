//! Sees which files change on the disk that is copied. When the new server's database follows the old one's, that is the only
//! thing it hears of. So anything else that changes has to be seen, and then the landing is one with a last cut.
//!
//! The kernel tells of every change to a file, by whom ever, but for what a program writes by way of memory that it shares
//! with the file. So nobody may do that when this begins. And it does not tell of all that happens in a container.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use touchdown_wire::FENCE;

use crate::server::Server;

const FAN_CLOEXEC: u32 = 0x1;
const FAN_NONBLOCK: u32 = 0x2;
const FAN_UNLIMITED_QUEUE: u32 = 0x10;
const FAN_REPORT_DIR_FID: u32 = 0x400;
const FAN_REPORT_NAME: u32 = 0x800;
const FAN_MARK_ADD: u32 = 0x1;
const FAN_MARK_FILESYSTEM: u32 = 0x100;
const FAN_Q_OVERFLOW: u64 = 0x4000;
/// Written to, its rights or times, closed by who could write, moved from and to, made, removed, and all that of folders.
const CHANGES: u64 = 0x2 | 0x4 | 0x8 | 0x40 | 0x80 | 0x100 | 0x200 | 0x4000_0000;
/// Of what the kernel says about a change, the part with the folder and the name in it.
const FOLDER_AND_NAME: u8 = 2;

pub struct Watch {
    from: File,
    /// A way into each filesystem, by the number that the kernel gives it.
    ways: HashMap<[u8; 8], File>,
    /// The folders that were seen before, by what the kernel calls them.
    folders: HashMap<Vec<u8>, Option<PathBuf>>,
    /// The database's own.
    data: PathBuf,
    changed: Option<PathBuf>,
}

impl Watch {
    pub fn begin(server: &Server, data: &Path) -> Result<Self> {
        let mounts = fs::read_to_string("/proc/self/mounts")?;
        ensure!(
            !mounts.lines().any(|line| line.split(' ').nth(2) == Some("overlay")),
            "there are containers on this server, and what changes in them is not seen"
        );
        let how = FAN_CLOEXEC | FAN_NONBLOCK | FAN_UNLIMITED_QUEUE | FAN_REPORT_DIR_FID | FAN_REPORT_NAME;
        // SAFETY: plain numbers.
        let from = unsafe { libc::syscall(libc::SYS_fanotify_init, how, libc::O_RDONLY) };
        ensure!(from >= 0, "this kernel does not tell which files change: {}", io::Error::last_os_error());
        // SAFETY: the kernel just gave this one to us, and nobody else has it.
        let from = File::from(unsafe { OwnedFd::from_raw_fd(from as i32) });
        let mut ways = HashMap::new();
        for mount in &server.mounts {
            let way = File::open(&mount.at).with_context(|| mount.at.display().to_string())?;
            // SAFETY: two open files, and no path, which means the second one.
            let marked = unsafe {
                libc::syscall(
                    libc::SYS_fanotify_mark,
                    from.as_raw_fd(),
                    FAN_MARK_ADD | FAN_MARK_FILESYSTEM,
                    CHANGES,
                    way.as_raw_fd(),
                    std::ptr::null::<libc::c_char>(),
                )
            };
            // The one that the firmware reads has no such numbers, and is written to by nobody but updates of the system,
            // which change other files too.
            if marked != 0 && !mount.freezes {
                continue;
            }
            ensure!(marked == 0, "the kernel does not watch {}: {}", mount.at.display(), io::Error::last_os_error());
            ways.insert(number(&way)?, way);
        }
        let watch = Self { from, ways, folders: HashMap::new(), data: data.to_owned(), changed: None };
        if let Some((program, path)) = shares(server, data)? {
            bail!("{program} writes to {} by way of memory, which is not seen", path.display());
        }
        Ok(watch)
    }

    /// Fails when something changed since this began that the database does not tell of.
    pub fn check(&mut self) -> Result<()> {
        let mut bytes = vec![0; 256 << 10];
        while self.changed.is_none() {
            let some = match self.from.read(&mut bytes) {
                Err(why) if why.kind() == io::ErrorKind::WouldBlock => break,
                Err(why) if why.kind() == io::ErrorKind::Interrupted => continue,
                read => read.context("hearing which files change")?,
            };
            let mut rest = &bytes[..some];
            while let Some((event, after)) = event(rest) {
                rest = after;
                if event.mask & FAN_Q_OVERFLOW != 0 {
                    bail!("more files changed than the kernel could tell of");
                }
                for (of, handle, name) in event.places() {
                    let Some(folder) = self.folder(of, handle)? else { continue };
                    let path = if name == b"." { folder } else { folder.join(OsStr::from_bytes(name)) };
                    if !allowed(&path, &self.data) {
                        self.changed.get_or_insert(path);
                    }
                }
            }
        }
        if let Some(path) = &self.changed {
            bail!("{} changed on the old server, which only a landing with a last cut takes along", path.display());
        }
        Ok(())
    }

    /// Where a folder is. None when it is gone, which its own folder told of.
    fn folder(&mut self, of: [u8; 8], handle: &[u8]) -> Result<Option<PathBuf>> {
        let key = [&of, handle].concat();
        if let Some(known) = self.folders.get(&key) {
            return Ok(known.clone());
        }
        let way = self.ways.get(&of).context("a file changed on a disk that is not watched")?;
        // As the kernel wants it: at a place that a number could be at.
        let mut aligned = vec![0u32; handle.len().div_ceil(4)];
        for (to, from) in aligned.iter_mut().zip(handle.chunks(4)) {
            let mut word = [0; 4];
            word[..from.len()].copy_from_slice(from);
            *to = u32::from_ne_bytes(word);
        }
        // SAFETY: the handle is as the kernel gave it, with its length at its beginning, and lives across the call.
        let opened = unsafe {
            libc::syscall(
                libc::SYS_open_by_handle_at,
                way.as_raw_fd(),
                aligned.as_ptr(),
                libc::O_PATH | libc::O_CLOEXEC,
            )
        };
        let path = if opened < 0 {
            None
        } else {
            // SAFETY: as above, the kernel just gave it to us.
            let opened = unsafe { OwnedFd::from_raw_fd(opened as i32) };
            Some(fs::read_link(format!("/proc/self/fd/{}", opened.as_raw_fd()))?)
        };
        // One that is gone may come again under the same number, and it is only asked for when something changes.
        if path.is_some() {
            if self.folders.len() > 4096 {
                self.folders.clear();
            }
            self.folders.insert(key, path.clone());
        }
        Ok(path)
    }
}

/// The kernel's number of a filesystem.
fn number(way: &File) -> Result<[u8; 8]> {
    // SAFETY: plain numbers, for which noughts will do.
    let mut about: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: the file is open, and the answer lives across the call.
    ensure!(unsafe { libc::fstatfs(way.as_raw_fd(), &raw mut about) } == 0, io::Error::last_os_error());
    // SAFETY: two numbers of 32 bits, which the C library does not show as such.
    Ok(unsafe { std::mem::transmute_copy::<libc::fsid_t, [u8; 8]>(&about.f_fsid) })
}

struct Event<'a> {
    mask: u64,
    /// What the kernel says about it, part by part.
    about: &'a [u8],
}

/// The first of these events, and what comes after it.
fn event(bytes: &[u8]) -> Option<(Event<'_>, &[u8])> {
    let length = u32::from_ne_bytes(*bytes.first_chunk()?) as usize;
    let head = usize::from(u16::from_ne_bytes(bytes.get(6..8)?.try_into().ok()?));
    let mask = u64::from_ne_bytes(bytes.get(8..16)?.try_into().ok()?);
    let about = bytes.get(head..length).filter(|_| head >= 24)?;
    Some((Event { mask, about }, &bytes[length..]))
}

impl<'a> Event<'a> {
    /// The number of the filesystem, the folder's handle with its two numbers before it, and the name in it.
    fn places(&self) -> Vec<([u8; 8], &'a [u8], &'a [u8])> {
        let (mut rest, mut places) = (self.about, Vec::new());
        while let Some(length) = rest.get(2..4).map(|two| usize::from(u16::from_ne_bytes([two[0], two[1]]))) {
            let Some(part) = rest.get(..length).filter(|_| length >= 4) else { break };
            if part[0] == FOLDER_AND_NAME
                && let Some(of) = part.get(4..12)
                && let Some(bytes) = part.get(12..16)
            {
                let end = 20 + u32::from_ne_bytes(bytes.try_into().unwrap()) as usize;
                if let (Some(handle), Some(name)) = (part.get(12..end), part.get(end..)) {
                    let name = name.split(|byte| *byte == 0).next().unwrap_or_default();
                    places.push((of.try_into().unwrap(), handle, name));
                }
            }
            rest = &rest[length..];
        }
        places
    }
}

/// Whether a file may change without the new server hearing of it.
fn allowed(path: &Path, data: &Path) -> bool {
    if let Ok(inside) = path.strip_prefix(data) {
        // What is in its log is all but its settings, which are right in its folder.
        let settings = inside.components().count() == 1 && inside.to_string_lossy().contains(".conf");
        return !settings;
    }
    // Notes that the system makes for itself, and what is gone after a start in any case. Of the logs the last lines are
    // missing on the new server.
    const NOTES: [&str; 14] = [
        "/var/log",
        "/var/cache",
        "/tmp",
        "/run",
        "/lost+found",
        "/var/lib/systemd",
        "/var/lib/private/systemd",
        "/var/lib/logrotate",
        "/var/lib/dhcp",
        "/var/lib/NetworkManager",
        "/var/lib/chrony",
        "/var/lib/snapd",
        "/var/lib/update-notifier",
        "/var/lib/fwupd",
    ];
    // Of a person who looks around while the server moves.
    const LEFT_BY_A_LOGIN: [&str; 4] = [".bash_history", ".psql_history", ".lesshst", ".viminfo"];
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    NOTES.iter().any(|note| path.starts_with(note))
        || LEFT_BY_A_LOGIN.iter().any(|left| name.starts_with(left))
        // Our own, and the folders that they are made in.
        || FENCE.iter().any(|own| path.starts_with(own) || Path::new(own).parent() == Some(path))
        || path == Path::new("/etc")
}

/// A program that shares memory with a file on this disk that it may write to, if there is one.
fn shares(server: &Server, data: &Path) -> Result<Option<(String, PathBuf)>> {
    use std::os::unix::fs::MetadataExt;
    let ours: Vec<u64> = server.mounts.iter().filter_map(|mount| Some(fs::metadata(&mount.at).ok()?.dev())).collect();
    for process in fs::read_dir("/proc")?.flatten() {
        if !process.file_name().as_bytes().iter().all(u8::is_ascii_digit) {
            continue;
        }
        let maps = fs::read_to_string(process.path().join("maps")).unwrap_or_default();
        for line in maps.lines() {
            let mut words = line.split_ascii_whitespace();
            let (Some(rights), Some(path)) = (words.nth(1), words.nth(3)) else { continue };
            if !(rights.starts_with("rw") && rights.ends_with('s') && path.starts_with('/')) {
                continue;
            }
            // Memory that has a name looks like a file too, and is on no disk of ours.
            let on_ours = fs::metadata(path).is_ok_and(|is| ours.contains(&is.dev()));
            if on_ours && !allowed(Path::new(path), data) {
                let name = fs::read_to_string(process.path().join("comm")).unwrap_or_default();
                return Ok(Some((name.trim().to_owned(), path.into())));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_may_change_unheard_is_told_from_what_may_not() {
        let data = Path::new("/var/lib/postgresql/15/main");
        let may = |path: &str| allowed(Path::new(path), data);
        for path in [
            "/var/lib/postgresql/15/main/base/5/16385",
            "/var/lib/postgresql/15/main/pg_wal/000000010000000000000001",
            "/var/log/journal/x/system.journal",
            "/var/lib/systemd/timers/stamp-logrotate.timer",
            "/etc/touchdown-fence/committed",
            "/etc/systemd/system/touchdown-fence.service",
            "/etc/systemd/system",
            "/root/.bash_history",
        ] {
            assert!(may(path), "{path}");
        }
        for path in [
            "/var/lib/postgresql/15/main/postgresql.auto.conf",
            "/var/lib/postgresql/15/other/base/5/1",
            "/etc/postgresql/15/main/pg_hba.conf",
            "/etc/systemd/system/shop.service",
            "/srv/uploads/a.jpg",
            "/var/lib/mysql/ibdata1",
            "/var/logs",
            "/",
        ] {
            assert!(!may(path), "{path}");
        }
    }

    #[test]
    fn what_the_kernel_says_is_taken_apart() {
        let handle = [&8u32.to_ne_bytes()[..], &1u32.to_ne_bytes(), &[9; 8]].concat();
        let part = |kind: u8, name: &[u8]| {
            let length = (12 + handle.len() + name.len()) as u16;
            [&[kind, 0][..], &length.to_ne_bytes(), &[7; 8], &handle, name].concat()
        };
        let about = [part(1, b""), part(FOLDER_AND_NAME, b"file\0\0\0\0")].concat();
        let head = [&(24 + about.len() as u32).to_ne_bytes()[..], &[3, 0], &24u16.to_ne_bytes(), &2u64.to_ne_bytes()];
        let one = [&head.concat()[..], &[0xff; 4], &[0; 4], &about].concat();
        let two = [one.clone(), one].concat();
        let (first, rest) = event(&two).unwrap();
        assert_eq!((first.mask, rest.len()), (2, two.len() / 2));
        assert_eq!(first.places(), [([7; 8], &handle[..], &b"file"[..])]);
        assert!(event(rest).is_some_and(|(_, rest)| rest.is_empty() && event(rest).is_none()));
    }
}

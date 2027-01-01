//! Sees which files change on the disk that is copied. When the new server's database follows the old one's, that is the only
//! thing it hears of. So anything else that changes has to be seen, and then the landing is one with a last cut.
//!
//! The kernel tells of every change to a file, by whom ever, but for what a program writes by way of memory that it shares
//! with the file. So nobody may do that when this begins, nor when the landing does. And it does not tell of all that happens in a container.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime};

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
    server: Server,
    data: PathBuf,
    since: SystemTime,
    seen: Arc<Mutex<Seen>>,
}

/// What is known of the changes until now. A thread of its own asks for them, so that they do not pile up in the kernel.
struct Seen {
    from: File,
    /// A way into each filesystem, by the number that the kernel gives it.
    ways: HashMap<[u8; 8], File>,
    /// The folders that were seen before, by what the kernel calls them.
    folders: HashMap<Vec<u8>, PathBuf>,
    /// The database's own.
    data: PathBuf,
    /// Why the database is no longer all that there is to hear of.
    changed: Option<String>,
}

impl Watch {
    pub fn begin(server: &Server, data: &Path) -> Result<Self> {
        let since = SystemTime::now();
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
            // The one that the firmware reads may have no such numbers, and is written to by nobody but updates of the
            // system, which change other files too.
            if marked != 0 && !mount.freezes {
                continue;
            }
            ensure!(marked == 0, "the kernel does not watch {}: {}", mount.at.display(), io::Error::last_os_error());
            ways.insert(number(&way)?, way);
        }
        let seen = Seen { from, ways, folders: HashMap::new(), data: data.to_owned(), changed: None };
        let seen = Arc::new(Mutex::new(seen));
        let asks = Arc::downgrade(&seen);
        thread::spawn(move || {
            while let Some(seen) = asks.upgrade() {
                seen.lock().unwrap().hear();
                drop(seen);
                thread::sleep(Duration::from_millis(100));
            }
        });
        let watch = Self { server: server.clone(), data: data.to_owned(), since, seen };
        watch.look_again()?;
        Ok(watch)
    }

    /// Fails when something changed since this began that the database does not tell of.
    pub fn check(&self) -> Result<()> {
        let mut seen = self.seen.lock().unwrap();
        seen.hear();
        match &seen.changed {
            Some(why) => bail!("{why}"),
            None => Ok(()),
        }
    }

    /// Fails when somebody is there whose changes the kernel does not tell of. That they came is not told either.
    pub fn look_again(&self) -> Result<()> {
        if let Some(what) = contained()? {
            bail!("there are containers on this server ({what}), and what changes in them is not seen");
        }
        if let Some((program, path)) = shares(&ours(&self.server), &self.data, self.since)? {
            bail!("{program} writes to {} by way of memory, which is not seen", path.display());
        }
        self.check()
    }
}

impl Seen {
    /// Takes in all that the kernel has to tell at this moment.
    fn hear(&mut self) {
        while self.changed.is_none() {
            match self.hear_some() {
                Ok(true) => {}
                Ok(false) => return,
                Err(why) => self.changed = Some(format!("{why:#}")),
            }
        }
    }

    fn hear_some(&mut self) -> Result<bool> {
        // For numbers of 64 bits.
        let mut bytes = vec![0_u64; 32 << 10];
        // SAFETY: the same memory as plain bytes, and borrowed for as long as they are.
        let bytes = unsafe { std::slice::from_raw_parts_mut(bytes.as_mut_ptr().cast::<u8>(), bytes.len() * 8) };
        let some = match self.from.read(bytes) {
            Err(why) if why.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(why) if why.kind() == io::ErrorKind::Interrupted => return Ok(true),
            read => read.context("hearing which files change")?,
        };
        let mut rest = &bytes[..some];
        while let Some((event, after)) = event(rest) {
            rest = after;
            if event.mask & FAN_Q_OVERFLOW != 0 {
                bail!("more files changed than the kernel could tell of");
            }
            let places = event.places();
            ensure!(!places.is_empty(), "a file changed, and the kernel does not say which");
            for (of, handle, name) in places {
                let Some(folder) = self.folder(of, handle)? else { continue };
                let path = if name == b"." { folder } else { folder.join(OsStr::from_bytes(name)) };
                if !allowed(&path, &self.data) {
                    bail!(
                        "{} changed on the old server, which only a landing with a last cut takes along",
                        path.display()
                    );
                }
            }
        }
        Ok(true)
    }

    /// Where a folder is. None when it is gone, which its own folder told of.
    fn folder(&mut self, of: [u8; 8], handle: &[u8]) -> Result<Option<PathBuf>> {
        let key = [&of, handle].concat();
        if let Some(known) = self.folders.get(&key) {
            return Ok(Some(known.clone()));
        }
        let way = self.ways.get(&of).context("a file changed on a disk that is not watched")?;
        // As the kernel wants it: at a place that a number could be at.
        let mut aligned = vec![0_u32; handle.len().div_ceil(4)];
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
        if opened < 0 {
            let why = io::Error::last_os_error();
            // One that is gone may come again under the same number, and is asked for again then.
            ensure!(why.raw_os_error() == Some(libc::ESTALE), "a folder in which something changed: {why}");
            return Ok(None);
        }
        // SAFETY: as above, the kernel just gave it to us.
        let opened = unsafe { OwnedFd::from_raw_fd(opened as i32) };
        let path = fs::read_link(format!("/proc/self/fd/{}", opened.as_raw_fd()))?;
        // One that was moved is found under its old name, but that was told of too. It is only the database's own that
        // changes all the time.
        if path.starts_with(&self.data) {
            self.folders.insert(key, path.clone());
        }
        Ok(Some(path))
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
        // What PostgreSQL makes itself. Its settings are there too, and whatever else somebody put there.
        const OWN: [&str; 7] =
            ["base", "global", "log", "PG_VERSION", "current_logfiles", "postmaster.pid", "postmaster.opts"];
        let mut parts = inside.components().map(|part| part.as_os_str().to_string_lossy());
        let Some(first) = parts.next() else { return true };
        // A slot for replication is in no log, so the new server knows of none that is made meanwhile. Ours may be there.
        if first == "pg_replslot" {
            return parts.next().is_none_or(|slot| slot.starts_with("touchdown_"));
        }
        return OWN.iter().any(|own| first.trim_end_matches(".tmp") == *own)
            || first.starts_with("pg_") && !first.contains(".conf");
    }
    // Notes that the system makes for itself or fetches anew, and what is gone after a start in any case. Of the logs the last
    // lines are missing on the new server. Nothing that somebody has set may be in here, so these names are narrow: next to the
    // notes of systemd is who may run services without a login, and next to those of snapd is what was set for a snap.
    const NOTES: [&str; 33] = [
        "/var/log",
        "/tmp",
        "/run",
        "/lost+found",
        "/var/cache/apt",
        "/var/cache/fontconfig",
        "/var/cache/fwupd",
        "/var/cache/ldconfig",
        "/var/cache/man",
        "/var/cache/motd-news",
        "/var/cache/snapd",
        "/var/lib/apt/daily_lock",
        "/var/lib/apt/lists",
        "/var/lib/apt/periodic",
        "/var/lib/systemd/coredump",
        "/var/lib/systemd/random-seed",
        "/var/lib/systemd/timers",
        "/var/lib/systemd/timesync",
        "/var/lib/private/systemd/timesync",
        "/var/lib/logrotate",
        "/var/lib/dhcp",
        "/var/lib/dhcpcd",
        "/var/lib/NetworkManager",
        "/var/lib/chrony",
        "/var/lib/fwupd",
        "/var/lib/plocate",
        // What Ubuntu greets each login with, ours too, and who was last here.
        "/var/lib/landscape/landscape-sysinfo.cache",
        "/var/lib/update-manager",
        "/var/lib/update-notifier",
        "/var/lib/ubuntu-release-upgrader",
        "/var/lib/lastlog",
        "/var/lib/wtmpdb",
        "/var/lib/sudo/lectured",
    ];
    // Of a person who looks around while the server moves.
    const LEFT_BY_A_LOGIN: [&str; 6] =
        [".bash_history", ".psql_history", ".lesshst", ".viminfo", ".sudo_as_admin_successful", "motd.legal-displayed"];
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    NOTES.iter().any(|note| path.starts_with(note))
        || LEFT_BY_A_LOGIN.iter().any(|left| name.starts_with(left))
        // Our own, and the folders that they are made in.
        || FENCE.iter().any(|own| path.starts_with(own) || Path::new(own).parent() == Some(path))
        || path == Path::new("/etc")
}

/// All processes, by their folders in `/proc`.
fn processes() -> Result<Vec<PathBuf>> {
    let mut all: Vec<PathBuf> = fs::read_dir("/proc")?.flatten().map(|process| process.path()).collect();
    all.retain(|path| path.file_name().is_some_and(|name| name.as_bytes().iter().all(u8::is_ascii_digit)));
    Ok(all)
}

/// What is mounted for a container, also where only that itself sees it. The kernel tells nothing of what is written there.
fn contained() -> Result<Option<String>> {
    let mut seen = Vec::new();
    for process in processes()? {
        let Ok(world) = fs::read_link(process.join("ns/mnt")) else { continue };
        if seen.contains(&world) {
            continue;
        }
        let mounts = fs::read_to_string(process.join("mounts")).unwrap_or_default();
        let is_one =
            |line: &&str| line.split(' ').nth(2).is_some_and(|kind| kind.contains("overlay") || kind == "aufs");
        if let Some(line) = mounts.lines().find(is_one) {
            return Ok(Some(line.split(' ').nth(1).unwrap_or_default().to_owned()));
        }
        seen.push(world);
    }
    Ok(None)
}

/// The numbers of the filesystems on this disk.
fn ours(server: &Server) -> Vec<u64> {
    server.mounts.iter().filter_map(|mount| Some(fs::metadata(&mount.at).ok()?.dev())).collect()
}

/// A program that changes files on these filesystems without a word of the kernel, if there is one.
fn shares(ours: &[u64], data: &Path, since: SystemTime) -> Result<Option<(String, PathBuf)>> {
    for process in processes()? {
        if let Some(path) = changes_by_memory(&process, ours, data, since) {
            let name = fs::read_to_string(process.join("comm")).unwrap_or_default();
            return Ok(Some((name.trim().to_owned(), path)));
        }
    }
    Ok(None)
}

/// The file that a program shares memory with and may write to by that, or that it has written to like that `since` then and
/// still has open. The kernel tells of such a file once nobody has it open any more.
fn changes_by_memory(process: &Path, ours: &[u64], data: &Path, since: SystemTime) -> Option<PathBuf> {
    // One that was removed since is nobody's any more once this server is off. Memory that has a name looks like a file too,
    // and is on no disk of ours.
    let on_ours = |is: &fs::Metadata| is.is_file() && is.nlink() > 0 && ours.contains(&is.dev());
    let maps = fs::read_to_string(process.join("maps")).unwrap_or_default();
    for (at, path) in maps.lines().filter_map(written_by_memory) {
        // By way of the program, as it may see another file under that name than we do.
        let file = fs::metadata(process.join("map_files").join(at)).or_else(|_| fs::metadata(path));
        if file.is_ok_and(|is| on_ours(&is)) && !allowed(Path::new(path), data) {
            return Some(path.into());
        }
    }
    for open in fs::read_dir(process.join("fd")).into_iter().flatten().flatten() {
        // A busy database has thousands open, so what costs least is asked first.
        let Ok(path) = fs::read_link(open.path()) else { continue };
        let changed = |is: fs::Metadata| on_ours(&is) && is.modified().is_ok_and(|then| then > since);
        if !path.is_absolute() || allowed(&path, data) || !fs::metadata(open.path()).is_ok_and(changed) {
            continue;
        }
        let about = fs::read_to_string(process.join("fdinfo").join(open.file_name())).unwrap_or_default();
        let flags = about.lines().find_map(|line| line.strip_prefix("flags:")).unwrap_or_default().trim();
        let may_write = i32::from_str_radix(flags, 8).is_ok_and(|flags| flags & libc::O_ACCMODE != libc::O_RDONLY);
        if may_write {
            return Some(path);
        }
    }
    None
}

/// Where a line of a program's `maps` is, as `map_files` has it, and the file behind it, if what the program writes there goes
/// to that file.
fn written_by_memory(line: &str) -> Option<(String, &str)> {
    // `7f0c-7f0d rw-s 00000000 08:01 1234    /a file`, and the name may have spaces in it.
    let mut words = line.split_ascii_whitespace();
    let (from, to) = words.next()?.split_once('-')?;
    let rights = words.next()?;
    let path = &line[line.find('/')?..];
    let at = format!("{}-{}", from.trim_start_matches('0'), to.trim_start_matches('0'));
    (rights.contains('w') && rights.ends_with('s')).then_some((at, path))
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
            "/var/lib/postgresql/15/main",
            "/var/lib/postgresql/15/main/current_logfiles.tmp",
            "/var/log/journal/x/system.journal",
            "/var/lib/systemd/timers/stamp-logrotate.timer",
            "/var/lib/systemd/random-seed",
            "/var/lib/postgresql/15/main/pg_replslot/touchdown_4711_0/state.tmp",
            "/var/lib/landscape/landscape-sysinfo.cache",
            "/home/ada/.cache/motd.legal-displayed",
            "/etc/touchdown-fence/committed",
            "/etc/systemd/system/touchdown-fence.service",
            "/etc/systemd/system",
            "/root/.bash_history",
        ] {
            assert!(may(path), "{path}");
        }
        for path in [
            "/var/lib/postgresql/15/main/postgresql.auto.conf",
            "/var/lib/postgresql/15/main/pg_hba.conf",
            "/var/lib/postgresql/15/main/conf.d/ours.conf",
            "/var/lib/postgresql/15/main/server.key",
            "/var/lib/postgresql/15/main/pg_replslot/theirs/state",
            "/var/lib/systemd/linger/ada",
            "/var/lib/systemd/deb-systemd-helper-enabled/shop.service.dsh-also",
            "/var/lib/snapd/state.json",
            "/var/lib/landscape/client/broker.bpickle",
            "/var/cache/nginx/1/a",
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
    fn who_writes_by_memory_is_seen() {
        let line = "7f00-7f01 rw-s 00000000 08:01 1234                       /srv/a shop/db.mdb";
        assert_eq!(written_by_memory(line), Some(("7f00-7f01".into(), "/srv/a shop/db.mdb")));
        let low = written_by_memory("00400000-00401000 rw-s 00000000 08:01 1 /srv/db").unwrap();
        assert_eq!(low.0, "400000-401000");
        assert_eq!(written_by_memory(&line.replace("rw-s", "rw-p")), None);
        assert_eq!(written_by_memory(&line.replace("rw-s", "r--s")), None);
        assert_eq!(written_by_memory("7f00-7f01 rw-s 00000000 00:01 1 anon"), None);
    }

    /// Maps it, writes to it that way, and lets go of the memory again if that is wanted.
    fn write_by_memory(file: &File, and_let_go: bool) {
        use std::ptr;
        let may = libc::PROT_READ | libc::PROT_WRITE;
        // SAFETY: memory of its own, as long as the file, and nobody else has the file.
        unsafe {
            let at = libc::mmap(ptr::null_mut(), 4096, may, libc::MAP_SHARED, file.as_raw_fd(), 0);
            assert_ne!(at, libc::MAP_FAILED);
            at.cast::<u8>().write_volatile(7);
            if and_let_go {
                assert_eq!(libc::munmap(at, 4096), 0);
            }
        }
    }

    #[test]
    fn a_file_written_by_memory_is_found_as_long_as_the_kernel_does_not_tell_of_it() {
        // Not in /tmp, where files may change.
        let folder = std::env::current_exe().unwrap().parent().unwrap().to_owned();
        let path = folder.join(format!("by-memory-{}", std::process::id()));
        fs::write(&path, [0; 4096]).unwrap();
        // The times of files are a few milliseconds behind the clock.
        thread::sleep(Duration::from_millis(50));
        let since = SystemTime::now();
        thread::sleep(Duration::from_millis(50));
        let ours = [fs::metadata(&folder).unwrap().dev()];
        let found =
            || changes_by_memory(Path::new("/proc/self"), &ours, Path::new("/var/lib/postgresql/15/main"), since);
        let file = File::options().read(true).write(true).open(&path).unwrap();
        assert_eq!(found(), None);
        write_by_memory(&file, true);
        assert_eq!(found().as_ref(), Some(&path));
        drop(file);
        assert_eq!(found(), None);
        let file = File::options().read(true).write(true).open(&path).unwrap();
        write_by_memory(&file, false);
        drop(file);
        assert_eq!(found().as_ref(), Some(&path));
        fs::remove_file(&path).unwrap();
        assert_eq!(found(), None);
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

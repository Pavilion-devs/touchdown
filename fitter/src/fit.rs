//! Changes a copy of a server's disk so that it runs on Virtax.
//!
//! This is done twice. First in a helper machine, on a copy that is thrown away: `prepare` makes what takes long, which
//! is a new start-up image with the drivers of Virtax's disks, and writes a disk from which a machine starts the
//! server's own kernel and then waits. And then in that machine (`wait.rs`), on the copy that is to run, while the old
//! server may be held: there nothing is made, and what was not seen before is refused.
//!
//! What it writes over is kept in the copy, under `/etc/touchdown/before`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CString;
use std::fs::{self, File};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use touchdown_fitter::compare::OF_THE_OLD_HOST;
use touchdown_fitter::cpio;
use touchdown_fitter::facts::{Card, Facts, State, Step};
use touchdown_fitter::settings::{self, Place, Start};

use crate::follow::{SOCKETS, Settings};
use crate::wait;
use touchdown_wire as wire;
use touchdown_wire::mapper::{self, Volume};
use touchdown_wire::tunnel;

/// Where the copy's root goes.
const ROOT: &str = "/touchdown/copy";
/// Start-up images that were made, each called by the hash of the one that it takes the place of.
pub const IMAGES: &str = "/touchdown/images";
/// The order, in the machine that waits for its disk.
pub const ORDER: &str = "/touchdown/order.json";
/// The disk that such a machine starts from, and the folder on it that is ours.
const STARTS: &str = "/touchdown/starts";
/// Our own things in the copy.
const OURS: &str = "/etc/touchdown";
/// How PostgreSQL is started this once.
const POSTGRESQL: [&str; 2] = ["/etc/touchdown/postgresql", "/etc/systemd/system/postgresql@.service.d/touchdown.conf"];
/// Not where programs belong, but other folders may be on a disk that is missing when it has to tell just that.
const PROGRAM: &str = "/etc/touchdown/fitter";
const EXPECTED: &str = "/etc/touchdown/expected.json";
const REPORT: &str = "touchdown-report.service";
/// The way by which those come who still go to the old server. The program is this one, and stays there.
const TUNNEL: [&str; 3] = ["touchdown-tunnel.service", "/etc/touchdown/tunnel", "/etc/touchdown/tunnel.json"];
/// What a server goes for that starts before the landing, the program by which its database follows the old one's, and what
/// that has to know.
pub const FOLLOW: [&str; 3] = ["touchdown-follow.target", "touchdown-follow.service", "/etc/touchdown/follow.json"];
/// What Debian and Ubuntu start for themselves, and what guards the network. None of it does anything with what the server is
/// there for, so it may start before the landing, and nobody waits for it then. Whatever is not named here waits.
const OF_THE_SYSTEM: [&str; 47] = [
    "accounts-daemon",
    "acpid",
    "apparmor",
    "apport",
    "blk-availability",
    "chrony",
    "console-setup",
    "dbus",
    "dbus-broker",
    "finalrd",
    "firewalld",
    "fwupd",
    "getty@tty1",
    "grub-common",
    "grub-initrd-fallback",
    "irqbalance",
    "lvm2-monitor",
    "ModemManager",
    "multipathd",
    "netfilter-persistent",
    "networkd-dispatcher",
    "nftables",
    "ntpsec",
    "plymouth-quit",
    "plymouth-quit-wait",
    "polkit",
    "qemu-guest-agent",
    "rsyslog",
    "secureboot-db",
    "serial-getty@ttyS0",
    "setvtrgb",
    "snapd",
    "snapd.apparmor",
    "snapd.seeded",
    "ssh",
    "sshd",
    "sysstat",
    "systemd-logind",
    "systemd-resolved",
    "systemd-timesyncd",
    "systemd-user-sessions",
    "thermald",
    "udisks2",
    "ufw",
    "unattended-upgrades",
    "upower",
    "uuidd",
];
/// The server's own tools make its boot menu again with what is in here.
const SPARED: &str = "/etc/default/grub.d/zz-touchdown.cfg";
/// By which order the copy was fitted.
const FITTED: &str = "/etc/touchdown/fitted";

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Order {
    /// What the old server was seen to be.
    pub facts: Facts,
    /// The kernel's name of the disk there, such as `sda`.
    pub disk: String,
    /// The volumes of LVM on that disk.
    pub volumes: Vec<Volume>,
    /// Changes nothing but what is needed to start it and to hear from it.
    pub bare: bool,
    /// Has the copy say over its serial port what it sees.
    pub report: bool,
    /// Commands that have to succeed in the copy.
    pub checks: Vec<String>,
    /// The user's own changes, as commands for a shell in the copy.
    pub fixes: Vec<String>,
    /// The copy's end of a tunnel to the old server, if that is to pass people on.
    pub tunnel: Option<tunnel::End>,
    /// Where the copy can hear the old server's database, if it may be asked to follow that.
    pub follow: Option<wire::follow::Place>,
    /// Whether it is to do so. Filled in here.
    pub follows: bool,
    /// What the user lets run before the old server's database is taken over.
    pub early: Vec<String>,
    /// What there is in the copy to mount. Filled in here.
    pub parts: Vec<Part>,
    /// What was found when this server's disk was prepared for. With it nothing is made, and nothing else is accepted.
    pub known: Option<Known>,
    /// Tells this order from all others. Filled in here.
    pub id: String,
}

/// A partition of the copy, or a volume of LVM in it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Part {
    /// Which partition it is, if it is one.
    pub number: Option<u32>,
    /// Where it is while the copy is fitted.
    pub device: PathBuf,
    /// All the names by which the server can ask for it.
    pub names: BTreeSet<String>,
}

/// The marks of files, and the hash of what was in each.
type Marks = BTreeMap<String, [String; 2]>;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Known {
    /// What the copy's own boot menu starts.
    pub start: Start,
    /// The start-up images by their hashes, and whether there is another to take its place.
    pub images: BTreeMap<String, bool>,
    pub marks: Marks,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Fitted {
    pub changes: Vec<String>,
    pub known: Known,
    /// The units that a start of the server goes for by no other name than that, if it has two starts at first.
    pub not_yet: Vec<String>,
    /// What it was spent on.
    pub took: Vec<Step>,
}

/// Tells what time is spent on.
struct Clock(Instant, Vec<Step>);

impl Clock {
    fn start() -> Self {
        Self(Instant::now(), vec![])
    }

    fn step(&mut self, name: &str) {
        self.1.push(Step { name: name.into(), seconds: self.0.elapsed().as_secs_f32() });
        self.0 = Instant::now();
    }
}

/// The disk with a copy, and all that can be mounted of it.
///
/// The volumes of LVM in it are made here, by what the kernel of the old server said of them. The system that runs here
/// need not know LVM for that, and does not have to wait until LVM has found them.
pub struct Opened {
    parts: Vec<Part>,
    volumes: Vec<Volume>,
}

impl Opened {
    /// Opens the disk that has this serial number.
    pub fn open(serial: &str, order: &Order) -> Result<Self> {
        let partitions = partitions(&disk(serial)?)?;
        let part = |(number, device): (&u32, &PathBuf)| Part {
            number: Some(*number),
            device: device.clone(),
            names: BTreeSet::new(),
        };
        let mut opened = Self { parts: partitions.iter().map(part).collect(), volumes: vec![] };
        for volume in &order.volumes {
            let device = mapper::make(volume, |number| partitions.get(&number).cloned())
                .with_context(|| format!("making the volume {} of LVM", volume.name))?;
            opened.volumes.push(volume.clone());
            let names = volume.paths.iter().map(|path| name_of(path)).collect();
            opened.parts.push(Part { number: None, device, names });
        }
        Ok(opened)
    }

    /// Whether the copy was fitted by this order before, so that it is a server of its own by now, and is not to be changed
    /// again.
    pub fn is_fitted(&self, order: &Order) -> Result<bool> {
        fs::create_dir_all(ROOT)?;
        for part in &self.parts {
            if mount(Some(&part.device), ROOT, Some("ext4"), libc::MS_RDONLY).is_err() {
                continue;
            }
            let by = fs::read_to_string(format!("{ROOT}{FITTED}")).unwrap_or_default();
            unmount(ROOT)?;
            if !order.id.is_empty() && by == order.id {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn fit(&self, order: Order) -> Result<Fitted> {
        self.fit_and(order, |_| Ok(()))
    }

    fn fit_and(&self, mut order: Order, then: impl FnOnce(&Fitted) -> Result<()>) -> Result<Fitted> {
        let mut clock = Clock::start();
        fs::create_dir_all(ROOT)?;
        fs::create_dir_all(IMAGES)?;
        let mut mounted = Mounted::default();
        let is_root = |part: &Part| {
            mount(Some(&part.device), ROOT, Some("ext4"), 0).is_ok() && {
                let has = |path: &str| Path::new(ROOT).join(path).exists();
                let found = has("etc/fstab") && (has("etc/os-release") || has("usr/lib/os-release"));
                found || {
                    let _ = unmount(ROOT);
                    false
                }
            }
        };
        ensure!(
            self.parts.iter().any(is_root),
            "found no Linux system with ext4 in the copy, which has {} partitions and {} volumes",
            self.parts.len() - self.volumes.len(),
            self.volumes.len()
        );
        mounted.0.push(ROOT.into());
        for part in ["/dev", "/proc", "/sys"] {
            let at = format!("{ROOT}{part}");
            mount(Some(Path::new(part)), &at, None, libc::MS_BIND)?;
            mounted.0.push(at);
        }
        order.parts.clone_from(&self.parts);
        for part in &mut order.parts {
            part.names.extend(names(&part.device)?);
        }
        clock.step("mount");

        // The rest happens with the copy as the whole world, so that its links lead where they lead there. The folder of the
        // images is outside of it, and so goes along open.
        let images = File::open(IMAGES)?;
        let number = images.as_raw_fd();
        let mut inside = Command::new("/proc/self/exe");
        inside.args(["inside", &number.to_string()]).stdin(Stdio::piped()).stdout(Stdio::piped());
        // SAFETY: between fork and exec it only makes one system call, about a file that is open.
        let keep_open = move || match unsafe { libc::fcntl(number, libc::F_SETFD, 0) } {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        };
        // SAFETY: as above.
        unsafe { inside.pre_exec(keep_open) };
        let fitted = (|| {
            let mut inside = in_the_copy(&mut inside).spawn().context("starting in the copy")?;
            let told = inside.stdin.take().context("no way in")?.write_all(&serde_json::to_vec(&order)?);
            let said = inside.wait_with_output()?;
            let last: String = String::from_utf8_lossy(&said.stdout).chars().take(300).collect();
            let ended = || format!("the fitting ended early, and said: {last}");
            let fitted: Result<Fitted, String> = serde_json::from_slice(&said.stdout).with_context(ended)?;
            told?;
            let fitted = fitted.map_err(anyhow::Error::msg)?;
            then(&fitted)?;
            anyhow::Ok(fitted)
        })();
        clock.0 = Instant::now();
        // Nothing of it may be only in this machine's memory when the disk is taken away. So this is done however it went,
        // and also for what was mounted inside.
        mounted.end()?;
        clock.step("unmount");
        let mut fitted = fitted?;
        clock.1.splice(1..1, fitted.took);
        fitted.took = clock.1;
        Ok(fitted)
    }

    /// Lets go of the disk, so that it can be taken away.
    pub fn close(mut self) -> Result<()> {
        while let Some(volume) = self.volumes.last() {
            mapper::remove(volume).with_context(|| format!("letting go of the volume {}", volume.name))?;
            self.volumes.pop();
        }
        Ok(())
    }

    /// Leaves the volumes to the server that starts from this disk. They are what LVM would make of it.
    pub fn leave(mut self) -> Result<()> {
        self.volumes.clear();
        Ok(())
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        for volume in self.volumes.iter().rev() {
            let _ = mapper::remove(volume);
        }
    }
}

/// Fits the disk that has this serial number, and writes what a machine needs to do the same by itself to the disk
/// `starts`, which is a copy of our boot disk.
pub fn prepare(serial: &str, starts: &str, order: Order) -> Result<Vec<String>> {
    let mut later = serde_json::to_value(&order)?;
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
    later["id"] = hash(format!("{} {later}", now.as_nanos()).as_bytes()).into();
    let copy = Opened::open(serial, &order)?;
    let fitted = copy.fit_and(order, |fitted| {
        later["known"] = serde_json::to_value(&fitted.known)?;
        write_starts(starts, &fitted.known, serde_json::to_vec(&later)?).context("the disk to start from")
    });
    let closed = copy.close();
    let fitted = fitted?;
    closed?;
    Ok(fitted.changes)
}

/// Writes the server's kernel, its start-up image and this program, for GRUB to start when it finds no server's disk.
fn write_starts(serial: &str, known: &Known, order: Vec<u8>) -> Result<()> {
    let Start { kernel, words } = &known.start;
    let device = partitions(&disk(serial)?)?.remove(&1).context("it has no first partition")?;
    fs::create_dir_all(STARTS)?;
    mount(Some(&device), STARTS, Some("vfat"), 0)?;
    let mut mounted = Mounted(vec![STARTS.into()]);
    let ours = format!("{STARTS}/touchdown");
    fs::create_dir_all(&ours)?;
    let mut files = vec![
        ("touchdown/fitter".to_owned(), 0o755, fs::read("/proc/self/exe")?),
        (ORDER.trim_start_matches('/').to_owned(), 0o600, order),
    ];
    for (image, _) in known.images.iter().filter(|(_, another)| **another) {
        let path = format!("{IMAGES}/{image}");
        files.push((path.trim_start_matches('/').to_owned(), 0o600, fs::read(&path).context(path)?));
    }
    if let Ok(balloon) = fs::read(format!("{ROOT}/lib/modules/{kernel}/kernel/drivers/virtio/virtio_balloon.ko")) {
        files.push((wait::BALLOON.trim_start_matches('/').to_owned(), 0o600, balloon));
    }
    fs::write(format!("{ours}/fitter"), cpio::archive(&files))?;
    for (from, to) in [("vmlinuz", "vmlinuz"), ("initrd.img", "initrd")] {
        let from = format!("{ROOT}/boot/{from}-{kernel}");
        fs::copy(&from, format!("{ours}/{to}")).with_context(|| format!("the copy has no {from}"))?;
    }
    // Without `quiet` the server waits for each line that it says as it starts, as a serial port takes a while for every
    // letter. That is most of a second, and this is the only start for which somebody waits. With `auto` systemd says all
    // that it does again as soon as something fails or takes long.
    // The first word is not for the kernel, which hands it on to systemd. After five mounts within a second that starts no
    // more of them until the second is over, and whatever needs one of them waits for as long. It holds until the server
    // is started again, so some limit stays, as that is there for servers on which mounts come and go all the time.
    let menu = format!(
        "echo \"Touchdown: starting the server's own kernel, which waits for the server's disk\"\n\
         linux ($root)/touchdown/vmlinuz SYSTEMD_DEFAULT_MOUNT_RATE_LIMIT_BURST=30 {words} \
         quiet systemd.show_status=auto rdinit=/touchdown/fitter\n\
         initrd ($root)/touchdown/initrd ($root)/touchdown/fitter\nboot\n"
    );
    fs::write(format!("{ours}/start.cfg"), menu)?;
    unmount(STARTS)?;
    mounted.0.clear();
    Ok(())
}

/// What was mounted, in this order.
#[derive(Default)]
struct Mounted(Vec<String>);

impl Mounted {
    fn end(mut self) -> Result<()> {
        for _ in 0..50 {
            // Something that was started in the copy, by a fix of the user's perhaps, and has not ended.
            for process in fs::read_dir("/proc")?.flatten() {
                let id = process.file_name().to_str().and_then(|id| id.parse().ok());
                if let (Some(id), Ok(root)) = (id, fs::read_link(process.path().join("root")))
                    && root == Path::new(ROOT)
                {
                    // SAFETY: a signal to a process that lives in the copy, and in nothing else.
                    unsafe { libc::kill(id, libc::SIGKILL) };
                }
            }
            // The copy may have mounted its `/boot` inside.
            let all = fs::read_to_string("/proc/self/mounts")?;
            let inside = all.lines().filter_map(|line| line.split(' ').nth(1)).filter(|at| at.starts_with(ROOT));
            for at in inside.collect::<Vec<_>>().into_iter().rev() {
                let _ = unmount(at);
            }
            if !fs::read_to_string("/proc/self/mounts")?.contains(ROOT) {
                self.0.clear();
                return Ok(());
            }
            thread::sleep(Duration::from_millis(100));
        }
        bail!("the copy is still in use after the fitting");
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        for at in self.0.iter().rev() {
            let _ = unmount(at);
        }
    }
}

fn in_the_copy(command: &mut Command) -> &mut Command {
    let enter = || {
        std::os::unix::fs::chroot(ROOT)?;
        std::env::set_current_dir("/")
    };
    // SAFETY: between fork and exec it only makes two system calls, with paths that were there before.
    unsafe { command.pre_exec(enter) }
}

/// The disk of this serial number, which Virtax sets to the block's name. Or of this path.
pub fn disk(serial: &str) -> Result<PathBuf> {
    if serial.starts_with("/dev/") {
        return Ok(serial.into());
    }
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(10) {
        if let Some(disk) = came(serial)? {
            return Ok(disk);
        }
        thread::sleep(Duration::from_millis(20));
    }
    bail!("no disk called {serial} came");
}

/// The disk of this serial number, if it is there already.
pub fn came(serial: &str) -> Result<Option<PathBuf>> {
    for disk in fs::read_dir("/sys/block")?.flatten() {
        let own = fs::read_to_string(disk.path().join("serial")).unwrap_or_default();
        let device = Path::new("/dev").join(disk.file_name());
        if own.trim() == serial && device.exists() {
            return Ok(Some(device));
        }
    }
    Ok(None)
}

fn partitions(disk: &Path) -> Result<BTreeMap<u32, PathBuf>> {
    let name = disk.file_name().context("a disk without a name")?;
    let known = || -> Result<BTreeMap<u32, PathBuf>> {
        let mut all = BTreeMap::new();
        for part in fs::read_dir(Path::new("/sys/block").join(name))?.flatten() {
            if let Ok(number) = fs::read_to_string(part.path().join("partition")) {
                all.insert(number.trim().parse()?, Path::new("/dev").join(part.file_name()));
            }
        }
        Ok(all)
    };
    let began = Instant::now();
    loop {
        // The kernel reads the table a moment after the disk came, and then one partition appears after the other. While
        // it is at it, nobody else can open the disk. So once that is possible, all of them are there.
        if !known()?.is_empty() {
            drop(File::open(disk)?);
            let all = known()?;
            if !all.is_empty() && all.values().all(|device| device.exists()) {
                return Ok(all);
            }
        }
        ensure!(began.elapsed() < Duration::from_secs(5), "the copy has no partitions");
        thread::sleep(Duration::from_millis(5));
    }
}

/// All names by which a partition can be asked for, as the server's own tools know them.
fn names(device: &Path) -> Result<BTreeSet<String>> {
    let mut blkid = Command::new("blkid");
    let blkid = blkid.args(["-c", "/dev/null", "-o", "export"]).arg(device).env("PATH", PATH);
    let said = in_the_copy(blkid).output().context("the copy has no blkid")?;
    let known = ["UUID", "LABEL", "PARTUUID", "PARTLABEL"];
    let said = String::from_utf8_lossy(&said.stdout).into_owned();
    let named = |line: &&str| line.split_once('=').is_some_and(|(kind, _)| known.contains(&kind));
    Ok(said.lines().filter(named).map(|line| line.replace('\\', "")).collect())
}

pub fn mount(what: Option<&Path>, at: &str, kind: Option<&str>, flags: libc::c_ulong) -> Result<()> {
    let text = |text: &str| CString::new(text).context("a path with a nought in it");
    let what_text = text(what.and_then(Path::to_str).unwrap_or("none"))?;
    let (at_text, kind_text) = (text(at)?, text(kind.unwrap_or("none"))?);
    // SAFETY: the three texts end with a nought and outlive the call, and no data is given.
    let done =
        unsafe { libc::mount(what_text.as_ptr(), at_text.as_ptr(), kind_text.as_ptr(), flags, std::ptr::null()) };
    ensure!(done == 0, "mounting {what_text:?} at {at}: {}", std::io::Error::last_os_error());
    Ok(())
}

pub fn unmount(at: &str) -> Result<()> {
    let text = CString::new(at)?;
    // SAFETY: the text ends with a nought and outlives the call.
    ensure!(unsafe { libc::umount2(text.as_ptr(), 0) } == 0, "{at}: {}", std::io::Error::last_os_error());
    Ok(())
}

const PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// Whether the copy has a program.
fn has(program: &str) -> bool {
    PATH.split(':').any(|folder| Path::new(folder).join(program).exists())
}

/// Runs a command of the copy, and answers what it wrote.
fn run(words: &[&str]) -> Result<String> {
    let ran = Command::new(words[0])
        .args(&words[1..])
        .env_clear()
        .envs([("PATH", PATH), ("LC_ALL", "C"), ("DEBIAN_FRONTEND", "noninteractive"), ("HOME", "/root")])
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("the copy has no {}", words[0]))?;
    let said = String::from_utf8_lossy(&[ran.stdout, ran.stderr].concat()).into_owned();
    ensure!(ran.status.success(), "`{}`: {}", words.join(" "), said.trim().lines().last().unwrap_or("it says nothing"));
    Ok(said)
}

/// Writes a file, and keeps what was there before.
fn write(path: &str, text: impl AsRef<[u8]>, mode: u32) -> Result<()> {
    let before = PathBuf::from(format!("{OURS}/before{path}"));
    if let Ok(old) = fs::metadata(path)
        && !path.starts_with(OURS)
        && !before.exists()
    {
        fs::create_dir_all(before.parent().context("no folder")?)?;
        fs::copy(path, &before)?;
        fs::set_permissions(&before, old.permissions())?;
    }
    if let Some(folder) = Path::new(path).parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(path, text).with_context(|| path.to_owned())?;
    Ok(fs::set_permissions(path, fs::Permissions::from_mode(mode))?)
}

/// Writes a file that is there already, with the rights that it has.
fn change(path: &str, text: &str) -> Result<()> {
    write(path, text, fs::metadata(path)?.permissions().mode() & 0o7777)
}

fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn files(folder: &str, ending: &str) -> Vec<String> {
    let all = fs::read_dir(folder).into_iter().flatten().flatten().map(|file| file.path());
    let mut all: Vec<String> = all.filter_map(|path| path.to_str().map(str::to_owned)).collect();
    all.retain(|path| path.ends_with(ending) && Path::new(path).is_file());
    all.sort();
    all
}

/// What happens with the copy as the whole world. `images` is a way to that folder from there.
pub fn inside(order: &Order, images: &str) -> Result<Fitted> {
    // First, as with this it would keep everyone away from itself.
    for path in wire::FENCE.iter().filter(|path| fs::symlink_metadata(path).is_ok()) {
        let folder = fs::symlink_metadata(path)?.is_dir();
        if folder { fs::remove_dir_all(path) } else { fs::remove_file(path) }.with_context(|| (*path).to_owned())?;
    }
    fs::create_dir_all(format!("{OURS}/before"))?;
    let mut clock = Clock::start();
    let (mut changes, mut not_yet) = (Vec::new(), Vec::new());
    let place = |what: &str| placed(order, what);
    let table = read("/etc/fstab");
    let words = table.lines().filter(|line| !line.trim_start().starts_with('#')).map(str::split_whitespace);
    let on_its_own = words.map(Iterator::collect).find(|words: &Vec<&str>| words.get(1) == Some(&"/boot"));
    if let Some(words) = on_its_own {
        let what = words[0].replace('"', "");
        let name = match place(&what) {
            Place::Here => name_of(&what),
            Place::Renamed(name) => name,
            Place::Gone => bail!("/boot is on {what}, which is not on the copied disk"),
        };
        // Not by its name, which a disk of the machine that this runs on may have too.
        let part = order.parts.iter().find(|part| part.names.contains(&name)).context("/boot has no partition")?;
        mount(Some(&part.device), "/boot", words.get(2).copied(), 0)?;
    }
    if !order.bare {
        let (text, said) = settings::fstab(&read("/etc/fstab"), place);
        if !said.is_empty() {
            change("/etc/fstab", &text)?;
            changes.extend(said);
        }
        network(&order.facts, &mut changes)?;
        clock.step("network");
        let leads = old_address(&order.facts, &mut changes)?;
        clock.step("old address");
        if let Some(end) = &order.tunnel {
            let tracks = (leads || order.facts.tracks.is_some()).then_some(room(&order.facts));
            way_in(&tunnel::End { tracks, ..end.clone() }, &mut changes)?;
        }
        clock.step("way in");
        old_host(&mut changes)?;
        // Who reports takes it away again.
        if order.report {
            let quick = postgresql(&order.facts, &mut changes)?;
            if order.follows {
                ensure!(quick, "PostgreSQL is not started here as Debian and Ubuntu do it");
                not_yet = follows(order, &mut changes)?;
            }
        }
    }
    clock.step("old host");
    let (images, marks) =
        if order.bare { Default::default() } else { drivers(order, images, &mut changes, &mut clock)? };
    let start = boot(place, &order.facts.kernel, &mut changes)?;
    clock.step("boot menu");
    let known = Known { start, images, marks };
    if let Some(before) = &order.known {
        ensure!(
            known.start == before.start,
            "the server starts Linux {} with other words or another version than in the rehearsal, which was {}",
            known.start.kernel,
            before.start.kernel
        );
    }
    for fix in &order.fixes {
        run(&["/bin/sh", "-c", fix]).with_context(|| format!("the fix `{fix}`"))?;
        changes.push(format!("ran `{fix}`"));
    }
    clock.step("fixes");
    if order.report {
        report(order)?;
    }
    write(FITTED, &order.id, 0o644)?;
    clock.step("report");
    Ok(Fitted { changes, known, not_yet, took: clock.1 })
}

/// `/dev/disk/by-uuid/x` is another way to write `UUID=x`.
fn name_of(what: &str) -> String {
    let by = what.strip_prefix("/dev/disk/by-").and_then(|rest| rest.split_once('/'));
    by.map_or_else(|| what.to_owned(), |(kind, name)| format!("{}={name}", kind.to_uppercase()))
}

fn placed(order: &Order, what: &str) -> Place {
    let name = name_of(what);
    if order.parts.iter().any(|part| part.names.contains(&name)) {
        return Place::Here;
    }
    let was = order.facts.fstab.iter().find(|wanted| wanted.what == what).map(|wanted| wanted.device.clone());
    let was = was.or_else(|| what.strip_prefix("/dev/").map(str::to_owned)).unwrap_or_default();
    let number = was.strip_prefix(&order.disk).filter(|_| !order.disk.is_empty());
    let number = number.and_then(|rest| rest.trim_start_matches('p').parse().ok());
    let part = number.and_then(|number: u32| order.parts.iter().find(|part| part.number == Some(number)));
    let names = part.map(|part| &part.names);
    match names.and_then(|names| names.iter().find(|name| name.starts_with("UUID=")).or(names.first())) {
        Some(name) => Place::Renamed(name.clone()),
        None => Place::Gone,
    }
}

fn network(facts: &Facts, changes: &mut Vec<String>) -> Result<()> {
    let card = facts.card.as_ref().context("the old server has no network card with a way out")?;
    ensure!(card.real, "the old server's way out is {}, a bridge or a bond, which is not supported yet", card.name);
    let name = &card.name;
    // Virtax gives one card, and firewalls and programs know the old one by its name.
    let link = format!("[Match]\nType=ether\nDriver=virtio_net\n\n[Link]\nName={name}\n");
    write("/etc/systemd/network/00-00-touchdown.link", link, 0o644)?;
    // The card gets that name in the middle of the start, as the old start-up image calls it by another. If networkd has just
    // looked at the card, it goes on to set it up, but then cannot tell who it is while udev gives it the name ("Failed to
    // configure DHCPv4 client: Device or resource busy"), and gives it up: a server without a network, once in a hundred
    // starts of Debian 12. So networkd starts when the card has its name.
    let named = format!("until [ -e /sys/class/net/{name} ]; do sleep 0.01; done");
    let wait = format!("[Service]\nExecStartPre=-/usr/bin/timeout 10 /bin/sh -c '{named}'\n");
    write("/etc/systemd/system/systemd-networkd.service.d/touchdown.conf", wait, 0o644)?;
    changes.push(format!("the network card is called {name}, as before"));

    if asks(card)? {
        changes.push(format!("{name} asks for its address, as Virtax gives one"));
    }
    Ok(())
}

/// Whether the copy starts this one of the units that set up its network.
fn starts(unit: &str) -> bool {
    let wants = ["multi-user", "graphical", "network-online", "sockets"].map(|target| format!("{target}.target.wants"));
    let folders = ["/etc/systemd/system", "/usr/lib/systemd/system", "/lib/systemd/system"];
    folders
        .iter()
        .any(|folder| wants.iter().any(|wants| fs::symlink_metadata(format!("{folder}/{wants}/{unit}")).is_ok()))
}

/// Has whatever sets up the card ask for an address, and answers whether anything had to change for that.
fn asks(card: &Card) -> Result<bool> {
    let (name, mut changed, mut known) = (card.name.as_str(), false, false);
    for path in files("/etc/netplan", ".yaml") {
        let old = read(&path);
        if let Some(new) = settings::netplan(&old, name, &card.hardware).with_context(|| path.clone())? {
            known = true;
            if new != old {
                change(&path, &new)?;
                changed = true;
            }
        }
    }
    let manual = |text: &str| text.replace(&format!("iface {name} inet dhcp"), &format!("iface {name} inet manual"));
    // `ifup` needs another program to ask for an address, and not every server has one.
    let client = ["dhclient", "udhcpc", "dhcpcd"].into_iter().any(has);
    let mut by_networkd = false;
    // The file may be left over from another time, when nothing reads it any more.
    let ifup = starts("networking.service") && has("ifup");
    let interfaces = [vec!["/etc/network/interfaces".into()], files("/etc/network/interfaces.d", "")].concat();
    for path in interfaces.into_iter().filter(|_| ifup) {
        let old = read(&path);
        if let Some(new) = settings::interfaces(&old, name).filter(|_| !known || client) {
            let new = if client { new } else { manual(&new) };
            by_networkd |= !client;
            known = true;
            if new != old {
                change(&path, &new)?;
                changed = true;
            }
        }
    }
    if known && !by_networkd {
        return Ok(changed);
    }
    if starts("NetworkManager.service") && !by_networkd {
        let text = format!(
            "[connection]\nid=touchdown\ntype=ethernet\ninterface-name={name}\nautoconnect-priority=999\n\n[ipv4]\nmethod=auto\n"
        );
        write("/etc/NetworkManager/system-connections/touchdown.nmconnection", text, 0o600)?;
        return Ok(true);
    }
    // The first file that fits a card is the one that counts.
    write(
        "/etc/systemd/network/00-00-touchdown.network",
        format!("[Match]\nName={name}\n\n[Network]\nDHCP=ipv4\n"),
        0o644,
    )?;
    run(&["systemctl", "enable", "--quiet", "systemd-networkd.service"])?;
    Ok(true)
}

/// For how many connections a copy that has to keep track of them gets room: as many as the old server had, and never few.
fn room(facts: &Facts) -> u32 {
    facts.tracks.unwrap_or_default().max(settings::ROOM)
}

/// Programs may be told to use the old address. It stays as one that the server has for itself. The answer is whether what
/// comes to the new address is led there, for which the kernel has to keep track of connections.
fn old_address(facts: &Facts, changes: &mut Vec<String>) -> Result<bool> {
    let mut leads = false;
    let Some(card) = &facts.card else {
        return Ok(leads);
    };
    for (at, address) in card.addresses.iter().enumerate() {
        let named = facts.named.get(address).map(Vec::as_slice).unwrap_or_default();
        // Those that wait on this address and on no other.
        let own: BTreeSet<u16> = facts
            .ports
            .iter()
            .filter(|port| !port.udp && port.address == *address)
            .filter(|port| {
                !facts.ports.iter().any(|other| {
                    !other.udp && other.port == port.port && ["0.0.0.0", "::"].contains(&other.address.as_str())
                })
            })
            .map(|port| port.port)
            .collect();
        if named.is_empty() && own.is_empty() {
            continue;
        }
        let unit = format!(
            "[Unit]\nDescription=Keeps the address that this server had before it moved\nDefaultDependencies=no\n\
             Wants=network-pre.target\nBefore=network-pre.target\n\n[Service]\nType=oneshot\nRemainAfterExit=yes\n\
             ExecStart=/bin/sh -c 'ip address replace {address}/32 dev lo'\n\n[Install]\nWantedBy=multi-user.target\n"
        );
        enable(&format!("touchdown-address-{at}.service"), &unit)?;
        let why = if named.is_empty() { String::new() } else { format!(", as it is named in {}", few(named)) };
        changes.push(format!("the old address {address} stays as one of its own{why}"));
        if own.is_empty() {
            continue;
        }
        let ports: Vec<u16> = own.into_iter().collect();
        let nft = has("nft");
        if !nft && !has("iptables") {
            // The rehearsal says so too, as nobody gets there then.
            continue;
        }
        let rules = settings::redirect(&card.name, address, &ports, nft)?;
        let (path, with) = (format!("{OURS}/redirect-{at}"), if nft { "nft -f" } else { "sh -e" });
        write(&path, rules, 0o644)?;
        let unit = format!(
            "[Unit]\nDescription=Leads what comes to the new address to programs that wait on the old one\n\
             After=network-pre.target nftables.service ufw.service netfilter-persistent.service \
             firewalld.service\n\n[Service]\n\
             Type=oneshot\nRemainAfterExit=yes\nExecStart=/bin/sh -c '{with} {path}'\nExecStart=-/bin/sh {OURS}/room\n\n\
             [Install]\nWantedBy=multi-user.target\n"
        );
        write(&format!("{OURS}/room"), format!("{}\n", settings::room(room(facts))), 0o644)?;
        leads = true;
        enable(&format!("touchdown-redirect-{at}.service"), &unit)?;
        let list: Vec<String> = ports.iter().map(u16::to_string).collect();
        changes.push(format!(
            "what comes to port {} is led to {address}, the only address its program uses",
            list.join(", ")
        ));
    }
    Ok(leads)
}

/// Has the copy let those in who are passed on by the old server.
fn way_in(end: &tunnel::End, changes: &mut Vec<String>) -> Result<()> {
    let [unit, program, settings] = TUNNEL;
    write(program, fs::read("/proc/self/exe")?, 0o755)?;
    write(settings, serde_json::to_vec(end)?, 0o600)?;
    let text = format!(
        "[Unit]\nDescription=Lets those in who still come to the address that this server had before it moved\n\
         After=network-pre.target systemd-modules-load.service nftables.service ufw.service netfilter-persistent.service \
         firewalld.service\n\n[Service]\nType=oneshot\nRemainAfterExit=yes\nExecStart={program} tunnel {settings}\n\
         Restart=on-failure\nRestartSec=1\n\n\
         [Install]\nWantedBy=multi-user.target\n"
    );
    enable(unit, &text)?;
    let addresses: Vec<String> = end.addresses.iter().map(ToString::to_string).collect();
    changes
        .push(format!("those who still come to {} are let in by a tunnel from the old server", addresses.join(", ")));
    Ok(())
}

fn few(all: &[String]) -> String {
    match all.len() {
        0..=3 => all.join(", "),
        many => format!("{} and {} more places", all[..2].join(", "), many - 2),
    }
}

fn enable(name: &str, unit: &str) -> Result<()> {
    write(&format!("/etc/systemd/system/{name}"), unit, 0o644)?;
    // As `systemctl enable` does, which takes a while each time.
    for target in unit.lines().filter_map(|line| line.strip_prefix("WantedBy=")).flat_map(str::split_whitespace) {
        let folder = format!("/etc/systemd/system/{target}.wants");
        fs::create_dir_all(&folder)?;
        let link = format!("{folder}/{name}");
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(format!("/etc/systemd/system/{name}"), link)?;
    }
    Ok(())
}

/// Turns off what belongs to the place where the server was.
fn old_host(changes: &mut Vec<String>) -> Result<()> {
    if Path::new("/etc/cloud").is_dir() && !Path::new("/etc/cloud/cloud-init.disabled").exists() {
        // It would take the copy for a new server, and give that new keys and settings.
        write("/etc/cloud/cloud-init.disabled", "", 0o644)?;
        changes.push("cloud-init is off, as it would set the server up again as a new one".into());
    }
    let there = |unit: &&&str| {
        ["/etc", "/usr/lib", "/lib"].iter().any(|folder| Path::new(&format!("{folder}/systemd/system/{unit}")).exists())
    };
    // These three do nothing on another host by themselves.
    let quiet = ["qemu-guest-agent.service", "open-vm-tools.service", "hv-kvp-daemon.service"];
    for unit in OF_THE_OLD_HOST.iter().filter(there).filter(|unit| !unit.starts_with("cloud-") && !quiet.contains(unit))
    {
        run(&["systemctl", "disable", "--quiet", unit])?;
        changes.push(format!("{unit} is off, as it belongs to the old host"));
    }
    Ok(())
}

/// Debian and Ubuntu start PostgreSQL with a script that sleeps for two seconds after it is ready, to see whether it stays
/// so. All that needs the database waits for that. So the script goes on as ever, but nobody waits for its end once
/// PostgreSQL has written down itself that it is ready, which is what `pg_ctl` goes by too. This is for the first start only.
/// Answers whether it is so.
fn postgresql(old: &Facts, changes: &mut Vec<String>) -> Result<bool> {
    const THEIRS: &str = "ExecStart=-/usr/bin/pg_ctlcluster --skip-systemctl-redirect %i start";
    let runs = old.units.iter().any(|unit| unit.name.starts_with("postgresql@") && unit.state == State::Runs);
    let unit = ["/usr/lib", "/lib"].map(|folder| read(&format!("{folder}/systemd/system/postgresql@.service")));
    // Where somebody has it start in another way, that is how it starts here.
    let mut own = fs::read_dir("/etc/systemd/system").into_iter().flatten().flatten();
    let own = own.any(|file| file.file_name().to_string_lossy().starts_with("postgresql@"));
    if !runs || own || !unit.iter().any(|unit| unit.lines().any(|line| line.trim() == THEIRS)) {
        return Ok(false);
    }
    let [script, setting] = POSTGRESQL;
    write(script, include_str!("postgresql.sh"), 0o755)?;
    write(setting, format!("[Service]\nExecStart=\nExecStart=-/bin/sh {script} %i\n"), 0o644)?;
    changes.push("PostgreSQL's first start is over when it is ready, and not two seconds later".into());
    Ok(true)
}

fn of_the_system(unit: &str) -> bool {
    let name = unit.strip_suffix(".service").or_else(|| unit.strip_suffix(".socket"));
    name.is_some_and(|name| OF_THE_SYSTEM.contains(&name))
}

/// Has the copy's first start go only as far as its database, which follows the old server's until that is closed. `follow.rs`
/// has the rest. Answers which units are not to start with that.
fn follows(order: &Order, changes: &mut Vec<String>) -> Result<Vec<String>> {
    let place = order.follow.clone().context("nobody said where the old server's database can be heard")?;
    let mut clusters = order.facts.units.iter().filter(|unit| unit.state == State::Runs);
    let cluster = clusters.find_map(|unit| unit.name.strip_prefix("postgresql@")?.strip_suffix(".service"));
    let cluster = cluster.context("the old server ran no PostgreSQL")?.to_owned();
    let (version, name) = cluster.split_once('-').context("a cluster without a version")?;
    let data = run(&["pg_conftool", "-s", version, name, "show", "data_directory"])?.trim().to_owned();
    // This makes one of it that follows. It takes the file away itself when it takes over.
    let sign = format!("{data}/standby.signal");
    let of = fs::metadata(&data).with_context(|| data.clone())?;
    write(&sign, "", 0o600)?;
    std::os::unix::fs::chown(&sign, Some(of.uid()), Some(of.gid()))?;
    // Where the old one is has to be said only this once, so none of the settings changes for it.
    let users = read("/etc/passwd");
    let of = of.uid().to_string();
    let user = users.lines().find(|line| line.split(':').nth(2) == Some(&of)).and_then(|line| line.split(':').next());
    let user = user.context("the database's files belong to nobody")?;
    let [script, _] = POSTGRESQL;
    let start = "--skip-systemctl-redirect \"$1\" start";
    let text = read(script);
    ensure!(text.contains(start), "our own script for PostgreSQL has changed");
    // Somebody may have brought it back from a backup once, up to a certain moment.
    // What a program of the user asks of it before the landing must not keep it from taking in the log.
    let gives_way = if order.early.is_empty() { "" } else { "-c max_standby_streaming_delay=2s " };
    let to_the_end =
        ["", "_lsn", "_name", "_time", "_xid"].map(|what| format!("-c recovery_target{what}=''")).join(" ");
    let words = format!(
        "-o \"-c primary_conninfo='host={SOCKETS} port=5432 user={user} application_name=touchdown' -c primary_slot_name='' -c restore_command='' \
         -c hot_standby=on {gives_way}-c recovery_min_apply_delay=0 -c wal_retrieve_retry_interval=100ms {to_the_end} \
         -c recovery_target_timeline=latest\""
    );
    write(script, text.replace(start, &format!("--skip-systemctl-redirect {words} \"$1\" start")), 0o755)?;

    let [target, unit, settings] = FOLLOW;
    let goes_for = run(&["systemctl", "get-default"])?.trim().to_owned();
    ensure!(goes_for.ends_with(".target"), "the copy's start goes for {goes_for}");
    let early =
        order.early.iter().map(|unit| if unit.contains('.') { unit.clone() } else { format!("{unit}.service") });
    let early: Vec<String> = early.collect();
    let own = Settings { place, cluster: cluster.clone(), target: goes_for.clone(), early: early.clone() };
    write(settings, serde_json::to_vec(&own)?, 0o600)?;
    let text = format!(
        "[Unit]\nDescription=Has the database follow that of the server that this one takes the place of\n\
         After=network.target\n\n[Service]\nExecStart={PROGRAM} follow {settings}\nStandardOutput=null\n"
    );
    write(&format!("/etc/systemd/system/{unit}"), text, 0o644)?;
    // Whichever of these sets up the network, as nothing else of the start is there to ask for it.
    let networks = ["systemd-networkd.service", "networking.service", "NetworkManager.service"];
    let mut networks: Vec<String> = networks.into_iter().filter(|unit| starts(unit)).map(str::to_owned).collect();
    // The database may listen at the old address. And whoever comes to that is let in by the others.
    let is_ours = |unit: &String| {
        ["touchdown-address-", "touchdown-redirect-", TUNNEL[0]].iter().any(|own| unit.starts_with(own))
    };
    let ours =
        fs::read_dir("/etc/systemd/system")?.flatten().map(|file| file.file_name().to_string_lossy().into_owned());
    networks.extend(ours.filter(|unit| is_ours(unit)));
    // Those that ran on the old server, and those that every start asks for and that end again.
    let started = order.facts.units.iter().filter(|unit| unit.state == State::Runs).map(|unit| unit.name.clone());
    let asked = OF_THE_SYSTEM.iter().map(|name| format!("{name}.service")).filter(|unit| starts(unit));
    networks.extend(started.filter(|unit| of_the_system(unit)).chain(asked));
    for name in &early {
        let there = order.facts.units.iter().any(|unit| unit.name == *name && unit.state == State::Runs);
        ensure!(there, "{name} is to start before the landing, and does not run on the old server");
        networks.push(name.clone());
    }
    if !early.is_empty() {
        // This is what they start after, and comes itself after the cluster.
        networks.push("postgresql.service".into());
    }
    networks.sort();
    networks.dedup();
    let networks = networks.join(" ");
    // That it comes before the rest changes nothing. But so systemd reads all the units that are to follow already now.
    let text = format!(
        "[Unit]\nDescription=As far as this server starts before it takes the place of another\nRequires=sysinit.target\n\
         Wants=network-online.target {networks} postgresql@{cluster}.service {unit}\nAfter=sysinit.target\nBefore={goes_for}\n"
    );
    write(&format!("/etc/systemd/system/{target}"), text, 0o644)?;
    changes.push(format!("the PostgreSQL {cluster} follows that of the old server until it takes over"));
    let with_any = ["/etc", "/usr/lib", "/lib"]
        .iter()
        .flat_map(|folder| ["wants", "requires"].map(|how| format!("{folder}/systemd/system/default.target.{how}")))
        .flat_map(|folder| fs::read_dir(folder).into_iter().flatten().flatten())
        .map(|file| file.file_name().to_string_lossy().into_owned());
    Ok(with_any.collect::<BTreeSet<_>>().into_iter().collect())
}

/// Virtax's disks need drivers that a server on other disks may have left out of its start-up image. Answers the images
/// that were there by their hashes and whether another took its place, and the marks of their files.
fn drivers(
    order: &Order,
    images: &str,
    changes: &mut Vec<String>,
    clock: &mut Clock,
) -> Result<(BTreeMap<String, bool>, Marks)> {
    let kernels: Vec<String> =
        files("/boot", "").into_iter().filter(|path| path.starts_with("/boot/vmlinuz-")).collect();
    let age = |path: &&String| fs::metadata(path).and_then(|is| is.modified()).ok();
    let newest = kernels.iter().max_by_key(age).and_then(|path| path.strip_prefix("/boot/vmlinuz-"));
    // The one that the boot menu starts is most often one of the others, but it has to be there in any case.
    let menu = ["/boot/grub/grub.cfg", "/boot/grub2/grub.cfg"].map(read).concat();
    let next = settings::start(&menu, &order.facts.kernel).map(|start| start.kernel);
    let wanted: BTreeSet<&str> =
        newest.into_iter().chain(next.as_deref()).chain([order.facts.kernel.as_str()]).collect();
    let (mut seen, mut marks) = (BTreeMap::new(), BTreeMap::new());
    let volumes = !order.volumes.is_empty();
    for kernel in wanted {
        let image = format!("/boot/initrd.img-{kernel}");
        let there = Path::new(&image).exists();
        let was = if there {
            let mark = mark(&image)?;
            // Reading it all takes up to half a second, for which nobody is served in a landing.
            let before = order.known.as_ref().and_then(|known| known.marks.get(&image));
            let was = match before.filter(|[then, _]| *then == mark) {
                Some([_, was]) => was.clone(),
                None => hash(&fs::read(&image)?),
            };
            marks.insert(image.clone(), [mark, was.clone()]);
            was
        } else {
            String::new()
        };
        let ready = format!("{images}/{was}");
        let another = match &order.known {
            _ if !there => {
                if order.known.is_none() {
                    lacks_drivers(kernel, None, volumes)?;
                }
                continue;
            }
            Some(known) => *known.images.get(&was).with_context(|| {
                format!(
                    "the start-up image of {kernel} is another one than in the rehearsal, which has to be done again"
                )
            })?,
            None => lacks_drivers(kernel, Some(&image), volumes)?,
        };
        seen.insert(was, another);
        clock.step("old start-up image");
        if !another {
            continue;
        }
        let drivers = "# The drivers of the old host's disks are not enough here.\nMODULES=most\n";
        write("/etc/initramfs-tools/conf.d/zz-touchdown", drivers, 0o644)?;
        if Path::new(&ready).exists() {
            let mode = fs::metadata(&image)?.permissions();
            fs::copy(&ready, &image).with_context(|| image.clone())?;
            fs::set_permissions(&image, mode)?;
        } else {
            run(&["update-initramfs", "-u", "-k", kernel])?;
            ensure!(
                !lacks_drivers(kernel, Some(&image), volumes)?,
                "the start-up image of {kernel} still lacks the drivers of Virtax's disks after it was made again"
            );
            fs::copy(&image, &ready).context("keeping the new start-up image")?;
        }
        changes
            .push(format!("the start-up image of {kernel} was made again, as it lacked the drivers of Virtax's disks"));
        clock.step("new start-up image");
    }
    Ok((seen, marks))
}

/// What the file system says of a file. The time of its last change is among it, which no program can set, and so whoever
/// writes to the file changes this.
fn mark(path: &str) -> Result<String> {
    let is = fs::metadata(path).with_context(|| path.to_owned())?;
    Ok(format!("{} {} {}.{} {}.{}", is.ino(), is.size(), is.mtime(), is.mtime_nsec(), is.ctime(), is.ctime_nsec()))
}

/// Whether a start-up image has no drivers for Virtax's disks. Fails when the kernel has none for its network card.
fn lacks_drivers(kernel: &str, image: Option<&str>, volumes: bool) -> Result<bool> {
    let config = read(&format!("/boot/config-{kernel}"));
    let built_in = |option: &str| config.lines().any(|line| line == format!("CONFIG_{option}=y"));
    let modules = format!("/lib/modules/{kernel}");
    // Nothing here can bring the driver, as the copy has no way out.
    ensure!(
        built_in("VIRTIO_NET") || !Path::new(&modules).exists() || holds(Path::new(&modules), "virtio_net.ko"),
        "the kernel {kernel} has no driver for Virtax's network card. On Ubuntu it is in linux-modules-extra-{kernel}: \
         install that on the old server"
    );
    let needed: Vec<&str> = [("VIRTIO_PCI", "virtio_pci"), ("VIRTIO_BLK", "virtio_blk")]
        .into_iter()
        .chain(volumes.then_some(("BLK_DEV_DM", "dm-mod")))
        .filter(|(option, _)| !built_in(option))
        .map(|(_, module)| module)
        .collect();
    let Some(image) = image.filter(|_| !needed.is_empty()) else {
        return Ok(false);
    };
    let inside = run(&["lsinitramfs", image])?;
    Ok(!needed.iter().all(|module| inside.contains(&format!("/{module}.ko"))))
}

fn hash(bytes: &[u8]) -> String {
    wire::hash(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether a folder has a file of this name somewhere, packed or not.
fn holds(folder: &Path, name: &str) -> bool {
    fs::read_dir(folder).into_iter().flatten().flatten().any(|entry| {
        let folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        entry.file_name().to_string_lossy().starts_with(name) || folder && holds(&entry.path(), name)
    })
}

/// Our boot disk looks for the file that this writes, and goes on with it to the server's own boot menu. Answers what
/// that starts.
fn boot(place: impl Fn(&str) -> Place, running: &str, changes: &mut Vec<String>) -> Result<Start> {
    let menu = ["/boot/grub", "/boot/grub2"].into_iter().find(|menu| Path::new(menu).join("grub.cfg").exists());
    let menu = menu.context("the copy has no boot menu of GRUB, and others are not supported yet")?;
    let path = format!("{menu}/grub.cfg");
    let before = read(&path);
    let (renamed, said) = settings::menu(&before, place);
    changes.extend(said);
    let text = settings::spare(&renamed);
    if text != renamed {
        changes.push(
            "Linux leaves 4 KiB of memory alone, as a restart on Virtax could go wrong by what is in there".into(),
        );
    }
    if text != before {
        change(&path, &text)?;
    }
    write(SPARED, settings::SPARED, 0o644)?;
    let start = settings::start(&text, running).context("the copy's boot menu starts no kernel")?;
    let alone = fs::metadata("/boot")?.dev() != fs::metadata("/")?.dev();
    let menu = if alone { menu.trim_start_matches("/boot") } else { menu };
    let text = format!(
        "# Touchdown's boot disk comes here, and goes on to this server's own boot menu.\n\
         set menu=($root){menu}\nif [ -s $menu/grubenv ]; then load_env --file $menu/grubenv; fi\nconfigfile $menu/grub.cfg\n"
    );
    write("/boot/touchdown.cfg", text, 0o644)?;
    Ok(start)
}

/// What a copy is held against when it has started.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Expected {
    pub facts: Facts,
    pub checks: Vec<String>,
    /// Whether nobody is served while it starts, and it has little left to start.
    pub hurry: bool,
}

/// Has the copy look at itself while it starts, also in emergency mode, and say what it sees.
fn report(order: &Order) -> Result<()> {
    let mut expected = Expected { facts: order.facts.clone(), checks: order.checks.clone(), hurry: order.follows };
    if order.tunnel.is_some() {
        // Its last line says why, if it is not there.
        let [unit, ..] = TUNNEL;
        let why = format!("journalctl -b -o cat -u {unit} | grep -o '\"why\":.*' | tail -1");
        expected.checks.push(format!("systemctl is-active --quiet {unit} || {{ {why}; false; }}"));
    }
    write(PROGRAM, fs::read("/proc/self/exe")?, 0o755)?;
    write(EXPECTED, serde_json::to_vec(&expected)?, 0o600)?;
    let unit = format!(
        "[Unit]\nDescription=Says over the serial port how this copy came up\nDefaultDependencies=no\n\n[Service]\n\
         ExecStart={PROGRAM} report {EXPECTED}\nStandardOutput=null\n\n[Install]\n\
         WantedBy=multi-user.target emergency.target rescue.target\n"
    );
    enable(REPORT, &unit)
}

/// Takes that away again, when the copy has said all it had to.
pub fn no_more_reports() {
    let [script, setting] = POSTGRESQL;
    let _ = fs::remove_file(setting);
    let _ = fs::remove_dir(Path::new(setting).parent().unwrap_or(Path::new(OURS)));
    // This has systemd read its units again. The script has to be there for as long as they name it.
    if run(&["systemctl", "disable", "--quiet", REPORT]).is_ok() {
        let _ = fs::remove_file(script);
    }
    let [target, unit, settings] = FOLLOW;
    for path in
        [target, unit].map(|unit| format!("/etc/systemd/system/{unit}")).iter().map(String::as_str).chain([settings])
    {
        let _ = fs::remove_file(path);
    }
    for path in [&format!("/etc/systemd/system/{REPORT}"), EXPECTED, PROGRAM] {
        let _ = fs::remove_file(path);
    }
}

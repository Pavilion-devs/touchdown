//! The first program of the machine that a copy is to run in. It is there before the copy is.
//!
//! The machine starts the server's own kernel, with the start-up image that the rehearsal made, and then this in place
//! of the image's own first program. That one is told to call this again where it first needs the server's disk, and does
//! all that comes before: it finds the devices and brings their drivers. So all of a start that does not need the disk is
//! over before the old server is held. When the disk comes, it is fitted, and the image goes on with it as with any start.

use std::convert::Infallible;
use std::fs::{self, File};
use std::os::fd::AsRawFd;
use std::os::unix::fs::symlink;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use crate::{fit, follow, serial};

/// The serial number of the server's disk.
const DISK: &str = "root";
/// And of one with which the server only starts as far as its database, which is to follow the old server's.
const FOLLOWS: &str = "follow";
/// Where the images of Debian and Ubuntu say how a server's disk is mounted. This is read right before it is.
const MOUNTS: &str = "/scripts/local";
/// What starts in every image of dracut before the disk is looked for.
const DRACUT: &str = "/usr/lib/systemd/system/dracut-initqueue.service";
/// The image would go on with a disk that is not fitted if this program was ended by force, so then it stops for good, and
/// the old server goes on. It counts from `starttime` how long a disk may take, and this one took as long as the landing.
const HOOK: &str = "
mount_top()
{
	/touchdown/fitter wait || while :; do sleep 9; done
	read -r starttime _ < /proc/uptime
	starttime=${starttime%%.*}
	local_top
}
";
/// The images that dracut makes, as on Ubuntu 26.04, are run by systemd. There this is one more unit, and whatever needs
/// the server's disk comes after it. When it is ended by force, none of those starts, and the machine stops for good. The
/// program that uses all memory may well be ended by the kernel, and that is no reason to end this one.
const UNIT: &str = "\
[Unit]
DefaultDependencies=no
After=systemd-udevd.service systemd-udev-trigger.service
FailureAction=halt-force
[Service]
Type=oneshot
RemainAfterExit=yes
TimeoutStartSec=infinity
OOMPolicy=continue
ExecStart=/touchdown/fitter wait
";
const NEEDS_THE_DISK: [&str; 5] = [
    "dracut-initqueue.service",
    "systemd-fsck-root.service",
    "systemd-fsck@.service",
    "systemd-repart.service",
    "sysroot.mount",
];
const OF_THE_KERNEL: [(&str, &str); 3] = [("proc", "/proc"), ("sysfs", "/sys"), ("devtmpfs", "/dev")];

/// How much memory is taken at once.
const PIECE: u64 = 16 << 20;
/// The least that a machine gets from its host.
const PAGE: usize = 4096;
/// People are still served meanwhile, but whoever asked for the landing waits.
const LONGEST: Duration = Duration::from_secs(40);

/// The driver by which a machine hands memory back to its host, if the server's kernel has it as a module.
pub const BALLOON: &str = "/touchdown/virtio_balloon.ko";
const ITS_KIND: &str = "virtio:d00000005v";

/// Writes to all memory that is free. A machine gets its memory from its host page by page, each at the moment when it
/// is first used, and that takes far longer than the use itself. So a server that starts, and above all a database that
/// reads its pages again, would wait for that once more for each of them.
///
/// What it writes are zeros, and nothing else may stay there. A machine that starts itself again keeps its memory, and its
/// firmware believes what it finds: with a 1 at 0x80B000 it takes itself for one whose memory is encrypted, fails at once,
/// and starts again, for ever.
pub fn warm() -> Result<()> {
    let began = Instant::now();
    // Should it be too much after all, only this program is ended, and not the first one, without which nothing goes on.
    fs::write("/proc/self/oom_score_adj", "1000")?;
    let all = fs::read_to_string("/proc/meminfo")?;
    let free = all.lines().find_map(|line| line.strip_prefix("MemAvailable:")).context("how much memory is free")?;
    let free: u64 = free.trim().trim_end_matches(" kB").parse::<u64>()? << 10;
    let left = AtomicU64::new(free.saturating_sub((free / 8).max(64 << 20)) / PIECE);
    let some = || {
        let mut held = Vec::new();
        while began.elapsed() < LONGEST
            && left.try_update(Ordering::Relaxed, Ordering::Relaxed, |left| left.checked_sub(1)).is_ok()
        {
            let mut piece = vec![0u8; PIECE as usize];
            // Nobody knows that it is a zero, or it would not be written.
            piece.iter_mut().step_by(PAGE).for_each(|byte| *byte = std::hint::black_box(0));
            held.push(std::hint::black_box(piece));
        }
        held
    };
    let held: Vec<_> = thread::scope(|scope| {
        let each = thread::available_parallelism().map_or(1, usize::from);
        let each: Vec<_> = (0..each).map(|_| scope.spawn(some)).collect();
        each.into_iter().filter_map(|one| one.join().ok()).collect()
    });
    let mib = held.iter().map(Vec::len).sum::<usize>() as u64 * (PIECE >> 20);
    println!("{}", json!({"mib": mib, "of": free >> 20, "seconds": began.elapsed().as_secs_f32()}));
    Ok(())
}

/// Has another program do so, and answers how it went. Nothing is said when it was too much, and it was ended for that.
fn warmed() -> Value {
    let ran = Command::new("/proc/self/exe").arg("warm").output();
    ran.ok().and_then(|ran| serde_json::from_slice(&ran.stdout).ok()).unwrap_or(Value::Null)
}

/// Whether the machine hands memory back to its host that it no longer uses. It does so 2 seconds later, and the host
/// takes it away. A server that starts uses and frees memory all the time, and would wait for the same pages again.
pub fn hand_back(on: bool) -> Result<()> {
    let driver = Path::new("/sys/bus/virtio/drivers/virtio_balloon");
    for device in fs::read_dir("/sys/bus/virtio/devices")?.flatten() {
        if !fs::read_to_string(device.path().join("modalias")).is_ok_and(|kind| kind.starts_with(ITS_KIND)) {
            continue;
        }
        ensure!(driver.exists(), "the driver for its memory is not there yet, and comes with the server's own start");
        if device.path().join("driver").exists() != on {
            let how = driver.join(if on { "bind" } else { "unbind" });
            fs::write(how, device.file_name().as_encoded_bytes()).context("the driver for its memory")?;
        }
    }
    Ok(())
}

/// What the kernel calls the kinds of devices that the machine has, by which it finds their drivers.
fn of_devices(folder: &Path, kinds: &mut Vec<String>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.file_name() == "modalias" {
            kinds.extend(fs::read_to_string(entry.path()).ok().map(|kind| kind.trim().to_owned()));
        } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            of_devices(&entry.path(), kinds);
        }
    }
}

/// Does not come back.
pub fn first_program(words: &[String]) -> ! {
    let Err(why) = start(words);
    failed(&why)
}

/// Comes back when the server's disk is there and fits.
pub fn in_the_image() {
    // LVM would make the same volumes, but this image only looks for them once a second. One without the rules for them
    // may be of a server that has only its data there. What it does not note of them is missing later, so it gets none.
    let folders = ["/etc/udev/rules.d", "/lib/udev/rules.d", "/usr/lib/udev/rules.d"];
    let mut rules = folders.iter().filter_map(|folder| fs::read_dir(folder).ok()).flatten().flatten();
    // They are called `55-dm.rules`, or have another number.
    let is_it = |name: &str| name.trim_start_matches(|sign: char| sign.is_ascii_digit()) == "-dm.rules";
    let knows_them = rules.any(|rule| is_it(&rule.file_name().to_string_lossy()));
    let left = take_on().and_then(|copy| if knows_them { copy.leave() } else { copy.close() });
    if let Err(why) = left {
        failed(&why);
    }
}

fn failed(why: &anyhow::Error) -> ! {
    loop {
        let _ = serial::say(&json!({"event": "failed", "why": format!("{why:#}")}));
        thread::sleep(Duration::from_secs(2));
    }
}

fn start(words: &[String]) -> Result<Infallible> {
    for (kind, at) in OF_THE_KERNEL {
        fs::create_dir_all(at)?;
        fit::mount(None, at, Some(kind), 0)?;
    }
    // Other images, and those that are told to mount in another way, do all of their work once the disk is there.
    let how = fs::read_to_string(MOUNTS).unwrap_or_default();
    let told = fs::read_to_string("/proc/cmdline")?;
    let another = told.split_whitespace().filter_map(|word| word.strip_prefix("boot=")).any(|way| way != "local");
    let by_systemd = fs::read_link("/init").is_ok_and(|to| to.ends_with("systemd")) && Path::new(DRACUT).exists();
    if how.contains("mount_top()") && how.contains("local_top()") && !another {
        fs::write(MOUNTS, how + HOOK)?;
    } else if by_systemd {
        let after = "[Unit]\nRequires=touchdown.service\nAfter=touchdown.service\n";
        // The disk comes when it comes, and not within the minute and a half that systemd gives it.
        let patient = "[Unit]\nJobTimeoutSec=infinity\nJobRunningTimeoutSec=infinity\n";
        let mut units = vec![("touchdown.service".to_owned(), UNIT), ("device.d/touchdown.conf".to_owned(), patient)];
        units.extend(NEEDS_THE_DISK.map(|unit| (format!("{unit}.d/touchdown.conf"), after)));
        for (name, text) in units {
            let path = Path::new("/etc/systemd/system").join(name);
            fs::create_dir_all(path.parent().context("no folder")?)?;
            fs::write(path, text)?;
        }
    } else {
        // Nobody is there yet who would hear of new volumes, so it is to find them by itself.
        take_on()?.close()?;
    }
    for (_, at) in OF_THE_KERNEL.iter().rev() {
        fit::unmount(at)?;
    }
    Err(Command::new("/init").args(words).exec()).context("going on with the server's own start")
}

/// Has the server's own start, which comes next, go for that and no more. This is where systemd looks first, and it is gone
/// with the next start.
fn only_as_far_as_the_database(not_yet: &[String]) -> Result<()> {
    let mounts = fs::read_to_string("/proc/mounts")?;
    let goes_along = mounts.lines().any(|line| line.split(' ').nth(1) == Some("/run"));
    ensure!(goes_along, "this server's start-up image keeps nothing for the server that starts from it");
    fs::create_dir_all(Path::new(follow::FIRST).parent().context("no folder")?)?;
    symlink(format!("/etc/systemd/system/{}", fit::FOLLOW[0]), follow::FIRST)?;
    // systemd asks for these by the name that all starts go for, whatever that leads to.
    for folder in follow::NOT_YET {
        fs::create_dir_all(folder)?;
        for unit in not_yet {
            symlink("/dev/null", Path::new(folder).join(unit))?;
        }
    }
    Ok(())
}

/// Waits for the server's disk, and fits it.
fn take_on() -> Result<fit::Opened> {
    // Those that are built into the kernel are not found, and those that are missing show soon enough.
    let modprobe = ["/sbin/modprobe", "/usr/sbin/modprobe"].into_iter().find(|path| Path::new(path).exists());
    for module in ["virtio_pci", "virtio_blk", "virtio_net", "ext4", "dm_mod"] {
        let _ = modprobe.map(|path| Command::new(path).args(["-q", module]).stderr(Stdio::null()).status());
    }
    // Some images bring `btrfs` only with the disk, and that tries out for half a second what this processor does best.
    // The others are there already where the image was asked first. Nobody waits for any of them yet.
    let mut kinds = vec!["btrfs".to_owned()];
    of_devices(Path::new("/sys/devices"), &mut kinds);
    let _ = modprobe.map(|path| Command::new(path).arg("-abq").args(kinds).stderr(Stdio::null()).status());
    // Here already, so that the server's own start does not bring it.
    if let Ok(balloon) = File::open(BALLOON) {
        // SAFETY: a system call about a file that is open, with words that end.
        unsafe { libc::syscall(libc::SYS_finit_module, balloon.as_raw_fd(), c"".as_ptr(), 0) };
    }
    let kept = hand_back(false);
    let mut memory = warmed();
    if let Err(why) = kept {
        memory = json!({"handed_back": format!("{why:#}"), "warmed": memory});
    }
    let mut said = None;
    let disk = loop {
        if let Some(disk) = [DISK, FOLLOWS].into_iter().find(|disk| fit::came(disk).is_ok_and(|came| came.is_some())) {
            break disk;
        }
        if said.is_none_or(|said: Instant| said.elapsed() > Duration::from_secs(2)) {
            serial::say(&json!({"event": "waiting"}))?;
            said = Some(Instant::now());
        }
        thread::sleep(Duration::from_millis(5));
    };
    let began = Instant::now();
    let mut order: fit::Order = serde_json::from_slice(&fs::read(fit::ORDER)?).context("the order")?;
    order.follows = disk == FOLLOWS;
    let copy = fit::Opened::open(disk, &order)?;
    // GRUB may have missed a disk that was fitted before, and that is then to start like any other.
    if !copy.is_fitted(&order)? {
        let follows = order.follows;
        let fitted = copy.fit(order)?;
        // Not with any later start of it.
        if follows {
            only_as_far_as_the_database(&fitted.not_yet)?;
        }
        let seconds = began.elapsed().as_secs_f32();
        // Briefly, as everyone waits for this, and a serial port is slow.
        let said = json!({"event": "fitted", "changes": fitted.changes.len(), "took": fitted.took, "memory": memory,
            "seconds": seconds});
        serial::say(&said)?;
    } else {
        // Nobody reports on this start, and so nobody would do this at its end.
        let _ = hand_back(true);
    }
    Ok(copy)
}

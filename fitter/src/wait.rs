//! The first program of the machine that a copy is to run in. It is there before the copy is.
//!
//! The machine starts the server's own kernel, with the start-up image that the rehearsal made, and then this in place
//! of the image's own first program. So all of a start that does not need the server's disk is over before the old server
//! is held. When the disk comes, it is fitted, and the image's own first program goes on with it as with any start.

use std::convert::Infallible;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde_json::{Value, json};

use crate::{fit, serial};

/// The serial number of the server's disk.
const DISK: &str = "root";
const OF_THE_KERNEL: [(&str, &str); 3] = [("proc", "/proc"), ("sysfs", "/sys"), ("devtmpfs", "/dev")];

/// How much memory is taken at once.
const PIECE: u64 = 16 << 20;
/// People are still served meanwhile, but whoever asked for the landing waits.
const LONGEST: Duration = Duration::from_secs(20);

/// Writes to all memory that is free, and gives it back. A machine gets its memory from its host page by page, each at the
/// moment when it is first used, and that takes far longer than the use itself. So a server that starts, and above all
/// a database that reads its pages again, would wait for that once more for each of them.
pub fn warm() -> Result<Value> {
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
            held.push(std::hint::black_box(vec![1u8; PIECE as usize]));
        }
        held
    };
    let pieces: usize = thread::scope(|scope| {
        let each = thread::available_parallelism().map_or(1, usize::from);
        let each: Vec<_> = (0..each).map(|_| scope.spawn(some)).collect();
        // Nothing is given back before all is taken, or the same memory would come again.
        let held: Vec<_> = each.into_iter().filter_map(|one| one.join().ok()).collect();
        held.iter().map(Vec::len).sum()
    });
    let seconds = began.elapsed().as_secs_f32();
    Ok(json!({"event": "warmed", "mib": pieces as u64 * (PIECE >> 20), "of": free >> 20, "seconds": seconds}))
}

/// Does not come back.
pub fn first_program(words: &[String]) -> ! {
    let Err(why) = wait_and_fit(words);
    loop {
        let _ = serial::say(&json!({"event": "failed", "why": format!("{why:#}")}));
        thread::sleep(Duration::from_secs(2));
    }
}

fn wait_and_fit(words: &[String]) -> Result<Infallible> {
    for (kind, at) in OF_THE_KERNEL {
        fs::create_dir_all(at)?;
        fit::mount(None, at, Some(kind), 0)?;
    }
    // Those that are built into the kernel are not found, and those that are missing show soon enough.
    let modprobe = ["/sbin/modprobe", "/usr/sbin/modprobe"].into_iter().find(|path| Path::new(path).exists());
    for module in ["virtio_pci", "virtio_blk", "virtio_net", "ext4"] {
        let _ = modprobe.map(|path| Command::new(path).args(["-q", module]).stderr(Stdio::null()).status());
    }
    if let Ok(ran) = Command::new("/proc/self/exe").arg("warm").stdin(Stdio::null()).output()
        && let Ok(warmed) = serde_json::from_slice::<Value>(&ran.stdout)
    {
        serial::say(&warmed)?;
    }
    let mut said = None;
    while fit::came(DISK)?.is_none() {
        if said.is_none_or(|said: Instant| said.elapsed() > Duration::from_secs(2)) {
            serial::say(&json!({"event": "waiting"}))?;
            said = Some(Instant::now());
        }
        thread::sleep(Duration::from_millis(5));
    }
    let began = Instant::now();
    let order = serde_json::from_slice(&fs::read(fit::ORDER)?).context("the order")?;
    // GRUB may have missed a disk that was fitted before, and that is then to start like any other.
    if !fit::is_fitted(DISK, &order)? {
        let fitted = fit::fit(DISK, order)?;
        let seconds = began.elapsed().as_secs_f32();
        // Briefly, as everyone waits for this, and a serial port is slow.
        let said = json!({"event": "fitted", "changes": fitted.changes.len(), "took": fitted.took, "seconds": seconds});
        serial::say(&said)?;
    }
    for (_, at) in OF_THE_KERNEL.iter().rev() {
        fit::unmount(at)?;
    }
    Err(Command::new("/init").args(words).exec()).context("going on with the server's own start")
}

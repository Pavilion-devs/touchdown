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
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde_json::json;

use crate::{fit, serial};

/// The serial number of the server's disk.
const DISK: &str = "root";
const OF_THE_KERNEL: [(&str, &str); 3] = [("proc", "/proc"), ("sysfs", "/sys"), ("devtmpfs", "/dev")];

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

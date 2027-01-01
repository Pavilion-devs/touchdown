//! Speaks over the serial port of the machine that this runs in.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use serde_json::Value;
use touchdown_fitter::said;

/// What is longer than this is said only once, as everyone waits for it.
const SHORT: usize = 1024;
/// And this is so long that nobody waits for it. It is said again later by who has the time.
const LONG: usize = 4096;
/// A port out of which nothing has gone for this long is stuck. The port of a machine is no real line, and is never slow.
const STUCK: Duration = Duration::from_millis(200);
/// Who speaks. What two say at once would end up in each other's lines.
static TURN: Mutex<()> = Mutex::new(());

/// Says it three times, as others write there too and may spoil a line.
///
/// Should the port be stuck, what is written there stays with the kernel, and whoever closes the port waits for half a
/// minute for it, and so does whoever opens it meanwhile. Everyone waits for what is said here, so then the kernel's own
/// log says it. That goes to the same port by another way, and gets it going again.
pub fn say(event: &Value) -> Result<()> {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let lines = said::lines(event.to_string().as_bytes());
    let text = format!("\r\n{}\r\n", lines.join("\r\n"));
    let again = if text.len() < LONG { lines } else { Vec::new() };
    let text = if text.len() < SHORT { text.repeat(3) } else { text };
    for port in ["/dev/ttyS0", "/dev/hvc0", "/dev/console"] {
        // Opened anew each time, as the login prompt hangs up on everyone when it starts.
        if let Ok(port) = open(port, &again) {
            if !is_out(&port, text.as_bytes()) {
                // Nobody waits for the rest when the port is closed, now or as this program ends.
                // SAFETY: a system call about a file that is open.
                unsafe { libc::tcflush(port.as_raw_fd(), libc::TCOFLUSH) };
                by_the_kernel(&again);
            }
            return Ok(());
        }
    }
    bail!("this machine has no serial port")
}

/// Opens a port. While somebody else closes one that is stuck, that waits too.
fn open(port: &str, lines: &[String]) -> std::io::Result<File> {
    let (opened, waits) = mpsc::channel::<()>();
    let lines = lines.to_vec();
    thread::spawn(move || {
        if waits.recv_timeout(STUCK) == Err(RecvTimeoutError::Timeout) {
            by_the_kernel(&lines);
        }
    });
    let port = OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY).open(port);
    drop(opened);
    port
}

/// Writes it, and answers whether all of it is out.
fn is_out(mut port: &File, mut text: &[u8]) -> bool {
    let (mut moved, mut before) = (Instant::now(), None);
    while moved.elapsed() < STUCK {
        match port.write(text) {
            Ok(written) => text = &text[written..],
            Err(why) if [ErrorKind::WouldBlock, ErrorKind::Interrupted].contains(&why.kind()) => {}
            // The login prompt hung up, and what was there is lost.
            Err(_) => return false,
        }
        let mut waits: libc::c_int = 0;
        // SAFETY: the kernel writes one number, for which there is room.
        if unsafe { libc::ioctl(port.as_raw_fd(), libc::TIOCOUTQ, &mut waits) } != 0 {
            return false;
        }
        let left = (text.len(), waits);
        if left == (0, 0) {
            return true;
        }
        if before != Some(left) {
            (moved, before) = (Instant::now(), Some(left));
        }
        thread::sleep(Duration::from_millis(1));
    }
    false
}

/// If there is no such log either, nothing else can be done, and it may be said again.
fn by_the_kernel(lines: &[String]) {
    // It takes ten lines in five seconds, unless it is told to take all.
    const TAKES: &str = "/proc/sys/kernel/printk_devkmsg";
    let took = fs::read_to_string(TAKES);
    let _ = fs::write(TAKES, "on\n");
    if let Ok(mut log) = OpenOptions::new().write(true).open("/dev/kmsg") {
        // Any line gets the port going. This one is first, as half a line may be out already, and that spoils the next.
        for line in ["touchdown: the serial port was stuck"].into_iter().chain(lines.iter().map(String::as_str)) {
            // As something that has to be seen at once, or a quiet kernel keeps it to itself.
            let _ = log.write_all(format!("<1>{line}\n").as_bytes());
        }
    }
    let _ = took.map(|took| fs::write(TAKES, took));
}

#[cfg(test)]
mod tests {
    use std::os::fd::{FromRawFd, OwnedFd};

    use super::*;

    /// Both ends of a terminal that nobody is at.
    fn terminal() -> (File, File) {
        let (mut ours, mut its) = (0, 0);
        let nothing = std::ptr::null_mut();
        // SAFETY: the kernel writes two numbers, and each is a file that nobody else has.
        unsafe {
            assert_eq!(libc::openpty(&mut ours, &mut its, nothing, nothing.cast(), nothing.cast()), 0);
            libc::fcntl(its, libc::F_SETFL, libc::O_NONBLOCK);
            (File::from(OwnedFd::from_raw_fd(ours)), File::from(OwnedFd::from_raw_fd(its)))
        }
    }

    #[test]
    fn nobody_waits_for_a_port_that_is_stuck() {
        let (_ours, its) = terminal();
        let began = Instant::now();
        // More than it holds, and nobody takes any of it.
        assert!(!is_out(&its, &[b'a'; 1 << 20]));
        assert!(began.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn what_is_long_has_its_time() {
        let (mut ours, its) = terminal();
        let reads = thread::spawn(move || {
            let (mut all, mut some) = (0, [0; 256]);
            while all < 20_000 {
                // Longer for all of it than a port may stand still.
                thread::sleep(Duration::from_millis(5));
                all += std::io::Read::read(&mut ours, &mut some).unwrap();
            }
            all
        });
        assert!(is_out(&its, &[b'a'; 20_000]));
        assert!(reads.join().unwrap() >= 20_000);
    }
}

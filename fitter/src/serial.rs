//! Speaks over the serial port of the machine that this runs in.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use serde_json::Value;
use touchdown_fitter::said;

/// What is longer than this is said again later by who has the time.
const SHORT: usize = 1024;
/// A port out of which nothing has gone for this long is stuck. The port of a machine is no real line, and is never slow.
const STUCK: Duration = Duration::from_millis(200);
/// Who speaks. What two say at once would end up in each other's lines.
static TURN: Mutex<()> = Mutex::new(());

/// Says it three times, as others write there too and may spoil a line.
///
/// Once in some hundred starts a port is stuck: what is written there stays with the kernel, and whoever closes the port
/// waits for half a minute for it. Everyone waits for what is said here, so then the kernel's own log says it. That goes to
/// the same port by another way, and gets it going again.
pub fn say(event: &Value) -> Result<()> {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let lines = said::lines(event.to_string().as_bytes());
    let text = format!("\r\n{}\r\n", lines.join("\r\n"));
    let short = text.len() < SHORT;
    let text = if short { text.repeat(3) } else { text };
    for port in ["/dev/ttyS0", "/dev/hvc0", "/dev/console"] {
        // Opened anew each time, as the login prompt hangs up on everyone when it starts.
        let flags = libc::O_NONBLOCK | libc::O_NOCTTY;
        if let Ok(port) = OpenOptions::new().write(true).custom_flags(flags).open(port) {
            if !is_out(&port, text.as_bytes()) {
                // Nobody waits for the rest when the port is closed, now or as this program ends.
                // SAFETY: a system call about a file that is open.
                unsafe { libc::tcflush(port.as_raw_fd(), libc::TCOFLUSH) };
                // If there is no such log either, nothing else can be done, and it may be said again.
                let _ = by_the_kernel(if short { &lines } else { &[] });
            }
            return Ok(());
        }
    }
    bail!("this machine has no serial port")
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

/// Any line of the kernel's gets the port going, so there is always one.
fn by_the_kernel(lines: &[String]) -> Result<()> {
    let mut log = OpenOptions::new().write(true).open("/dev/kmsg")?;
    for line in lines.iter().map(String::as_str).chain(["touchdown: the serial port was stuck"]) {
        // As something that has to be seen at once, or a quiet kernel keeps it to itself.
        log.write_all(format!("<1>{line}\n").as_bytes())?;
    }
    Ok(())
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

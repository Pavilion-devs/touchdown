//! Holds the server's writes for a moment, with a watchdog beside the agent that lets them go on whatever happens.
//!
//! A frozen filesystem holds back everyone who writes to it, for as long as it stays frozen, and it stays frozen when
//! the program that froze it dies. So before the first freeze the agent starts itself once more as a watchdog, which
//! lets go when the time is up, or as soon as the agent is gone. The watchdog opens all it needs before anything is
//! frozen, is kept in memory, and touches no file while it lasts: writing one line to a frozen disk would hang it too.
//! It ignores the signals that ask a program to end, as a shutdown sends them to the agent and to it alike.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};

use crate::copier;
use crate::fence::{self, Fence};
use crate::server::{self, Server};

const FIFREEZE: libc::c_ulong = 0xC004_5877;
const FITHAW: libc::c_ulong = 0xC004_5878;

/// What the agent says to the watchdog, each followed by a time in milliseconds, and what it hears back.
const ARM: u8 = b'A';
const DISARM: u8 = b'D';
const ASK: u8 = b'?';
const DONE: u8 = b'd';
const TOO_LATE: u8 = b'x';

pub struct Filesystems {
    server: Server,
    /// Those whose writes the kernel can hold, in the order to freeze.
    freeze: Vec<File>,
    /// Those it cannot, such as the one that the firmware reads.
    rest: Vec<File>,
    watchdog: Child,
    say: ChildStdin,
    hear: ChildStdout,
    /// Goes up before the writes are held, and is opened when they go on.
    pub fence: Option<Fence>,
    /// Whether the writes are held when the fence is up. They are not when the new server's database follows this one's.
    holds: bool,
    /// The name of this agent, by which it and its watchdog know their fence from that of another landing.
    pub own: String,
}

impl Filesystems {
    pub fn new(server: &Server) -> Result<Self> {
        let open = |at: &PathBuf| File::open(at).with_context(|| at.display().to_string());
        let frozen: Vec<&PathBuf> = server.mounts.iter().filter(|mount| mount.freezes).map(|mount| &mount.at).collect();
        ensure!(!frozen.is_empty(), "nothing on {} can be frozen", server.name);
        let own =
            fs::read_to_string("/proc/sys/kernel/random/uuid").context("a name for this agent")?.trim().to_owned();
        let mut watchdog = Command::new("/proc/self/exe");
        watchdog
            .args(["watchdog", &own])
            .args(&frozen)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Which may be a file on the disk that is frozen.
            .stderr(Stdio::null())
            // Not in the agent's group, so that what is sent to the group does not end both.
            .process_group(0);
        let mut watchdog = watchdog.spawn().context("starting the watchdog")?;
        let say = watchdog.stdin.take().context("the watchdog's input")?;
        let mut hear = watchdog.stdout.take().context("the watchdog's output")?;
        let mut ready = [0];
        hear.read_exact(&mut ready).context("the watchdog did not start")?;
        Ok(Self {
            server: server.clone(),
            freeze: frozen.into_iter().map(open).collect::<Result<_>>()?,
            rest: server
                .mounts
                .iter()
                .filter(|mount| !mount.freezes)
                .map(|mount| open(&mount.at))
                .collect::<Result<_>>()?,
            watchdog,
            say,
            hear,
            fence: None,
            holds: true,
            own,
        })
    }

    fn hold(&self) -> Result<()> {
        for filesystem in &self.freeze {
            server::ioctl(filesystem.as_raw_fd(), FIFREEZE, std::ptr::null_mut())
                .context("the kernel would not hold the server's writes")?;
        }
        // What cannot be frozen is at least written out, and seen by the tracker if it is written to again. The others
        // must be left alone: writing out a frozen filesystem can wait for its thaw, and keep the thaw waiting too.
        for filesystem in &self.rest {
            server::sync_filesystem(filesystem)?;
        }
        Ok(())
    }

    /// Raises the fence, for so long at the most, and holds no writes. `thaw` opens it again.
    pub fn close(&mut self, longest: Duration) -> Result<()> {
        self.tell(ARM, longest)?;
        self.holds = false;
        self.fence.as_mut().context("there is no fence")?.raise(true)
    }

    /// Tells the watchdog to let go no more by itself, and answers whether it had not. It still does when the agent is gone.
    pub fn stand_down(&mut self) -> Result<bool> {
        self.tell(DISARM, Duration::ZERO)
    }

    /// Answers whether the watchdog has not let go since it was armed.
    fn tell(&mut self, what: u8, longest: Duration) -> Result<bool> {
        let mut message = [what, 0, 0, 0, 0];
        message[1..].copy_from_slice(&(longest.as_millis() as u32).to_le_bytes());
        let mut heard = [0];
        self.say
            .write_all(&message)
            .and_then(|()| self.hear.read_exact(&mut heard))
            .context("the watchdog is gone, and nothing is frozen without it")?;
        Ok(heard[0] == DONE)
    }

    /// Fails when there is more to hold than there was at the start. Nobody has to be held to find that out.
    pub fn is_as_it_was(&self) -> Result<()> {
        self.server.is_as_it_was()
    }
}

impl copier::Freezer for Filesystems {
    fn settle(&mut self) -> Result<()> {
        for filesystem in self.freeze.iter().chain(&self.rest) {
            server::sync_filesystem(filesystem)?;
        }
        Ok(())
    }

    fn spare_memory(&self) -> Result<u64> {
        Ok(server::free_memory()? / 4)
    }

    fn freeze(&mut self, longest: Duration) -> Result<()> {
        self.tell(ARM, longest)?;
        // In this order: once it is up, the watchdog has to know when to open it.
        let held = self.fence.as_mut().map_or(Ok(()), |fence| fence.raise(true)).and_then(|()| self.hold());
        // Only now, as from here on nothing can come to it unseen. It takes a few thousandths of a second.
        let held = held.and_then(|()| self.server.is_as_it_was());
        if held.is_err() {
            self.thaw()?;
        }
        held
    }

    fn held(&mut self) -> Result<bool> {
        self.tell(ASK, Duration::ZERO)
    }

    fn thaw(&mut self) -> Result<bool> {
        let mut held = true;
        let holds = std::mem::replace(&mut self.holds, true);
        // All of them, whatever happens to one.
        for filesystem in self.freeze.iter().rev().filter(|_| holds) {
            held &= thaw(filesystem).is_ok();
        }
        let open = self.fence.as_mut().map_or(Ok(()), |fence| fence.raise(false));
        held &= self.tell(DISARM, Duration::ZERO)?;
        open.map(|()| held)
    }
}

impl Drop for Filesystems {
    fn drop(&mut self) {
        for filesystem in self.freeze.iter().rev() {
            let _ = thaw(filesystem);
        }
        let _ = self.watchdog.kill();
        let _ = self.watchdog.wait();
    }
}

fn thaw(filesystem: &File) -> io::Result<()> {
    server::ioctl(filesystem.as_raw_fd(), FITHAW, std::ptr::null_mut())
}

/// For the agent itself, so that it does not have to wait for memory while it holds the server. It is also the first
/// to be ended when the server runs out of memory, and not one of the server's own programs.
pub fn stay_in_memory() -> Result<()> {
    fs::write("/proc/self/oom_score_adj", "1000").context("/proc/self/oom_score_adj")?;
    lock_memory()
}

fn lock_memory() -> Result<()> {
    // SAFETY: no memory of ours is involved.
    match unsafe { libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()).context("staying in memory"),
    }
}

/// What the watchdog runs. It ends with the agent.
pub fn watchdog(own: &str, mounts: &[String]) -> Result<()> {
    let filesystems: Vec<File> =
        mounts.iter().map(|at| File::open(at).with_context(|| at.clone())).collect::<Result<_>>()?;
    // The last to be ended when memory runs out, and never waiting for memory that was written to disk.
    fs::write("/proc/self/oom_score_adj", "-1000").context("/proc/self/oom_score_adj")?;
    lock_memory()?;
    for signal in
        [libc::SIGTERM, libc::SIGINT, libc::SIGHUP, libc::SIGQUIT, libc::SIGTSTP, libc::SIGUSR1, libc::SIGUSR2]
    {
        // SAFETY: ignoring a signal runs no code of ours.
        unsafe { libc::signal(signal, libc::SIG_IGN) };
    }
    let let_go = || {
        for filesystem in filesystems.iter().rev() {
            let _ = thaw(filesystem);
        }
        // Nobody would be served otherwise. This does nothing once the landing was committed.
        let _ = fence::call_off(own);
    };
    say(DONE)?;

    let mut until: Option<Instant> = None;
    let mut late = false;
    loop {
        let wait = match until {
            // A freeze may still be under way when its time is up, and would then be complete after the first try. So
            // it is tried until the agent says that it is over.
            Some(_) if late => 50,
            Some(until) => until.saturating_duration_since(Instant::now()).as_millis() as libc::c_int + 1,
            None => -1,
        };
        let mut from = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
        // SAFETY: one entry, which lives across the call.
        let ready = unsafe { libc::poll(&raw mut from, 1, wait) };
        if ready < 0 {
            // It cannot wait, as when the kernel is out of memory. Then it does not trust the clock either.
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                late = until.is_some();
                let_go();
                std::thread::sleep(Duration::from_millis(50));
            }
            continue;
        }
        if ready == 0 {
            late = true;
            let_go();
            continue;
        }
        let mut message = [0; 5];
        if io::stdin().read_exact(&mut message).is_err() {
            // The agent is gone. A landing that it was in the middle of is called off, unless it was committed.
            let_go();
            return fence::settle_own(own);
        }
        let time = u32::from_le_bytes(message[1..].try_into().unwrap());
        match message[0] {
            ARM => {
                late = false;
                until = Some(Instant::now() + Duration::from_millis(time.into()));
                say(DONE)?;
            }
            ASK => say(if late || until.is_none_or(|until| Instant::now() >= until) { TOO_LATE } else { DONE })?,
            _ => {
                until = None;
                if late {
                    let_go();
                }
                say(if std::mem::take(&mut late) { TOO_LATE } else { DONE })?;
            }
        }
    }
}

fn say(what: u8) -> io::Result<()> {
    let mut to = io::stdout();
    to.write_all(&[what])?;
    to.flush()
}

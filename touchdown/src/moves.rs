//! The moves that an agent began (see `mcp`). Each is a `touchdown approach` of its own that goes on when whoever began it
//! has ended, and all that others need to know of it lies in one folder: what happened, a line for each event, and a pipe
//! for orders.

use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

use crate::words::in_words;

/// An order goes to the pipe at once or not at all, up to this length on every system.
const LONGEST: usize = 500;

pub struct Move {
    pub name: String,
    folder: PathBuf,
}

/// Where a move stands, as its events tell.
#[derive(Default)]
pub struct Stand {
    pub server: String,
    pub open: Vec<String>,
    checks: Vec<String>,
    pub runs: bool,
    /// How much of the first round is done, up to 1.
    done: f64,
    ready: bool,
    pub copied: bool,
    pub rehearsing: bool,
    /// The last rehearsal, if it passed and nothing was changed since.
    pub passed: Option<Value>,
    /// What a shell runs in every copy.
    pub fixes: Vec<String>,
    pub landing: bool,
    pub stopping: bool,
    /// Something finds out how it ended, or clears away.
    pub settling: bool,
    /// Which server serves, once a landing has ended.
    pub serves: Option<String>,
    unsettled: bool,
    failed: bool,
    /// What it had made on Virtax is gone.
    removed: bool,
    /// What happened since the last order, in words.
    pub since: Vec<String>,
}

/// What breaks a line, or shows letters in another order than they have, or not at all.
fn hides(c: char) -> bool {
    let unseen = matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
    // A space of another kind parts words for some and not for others.
    c.is_control() || unseen || (c.is_whitespace() && c != ' ')
}

/// Whether each order and each event stays one line, and says what it seems to say.
pub fn plain(words: &str) -> Result<()> {
    ensure!(!words.contains(hides), "this has to be one line, without characters that cannot be seen");
    Ok(())
}

pub fn home() -> Result<PathBuf> {
    let of = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    let state = of("XDG_STATE_HOME").or_else(|| Some(of("HOME")?.join(".local/state")));
    Ok(state.context("neither HOME nor XDG_STATE_HOME says where to keep the moves")?.join("touchdown"))
}

impl Move {
    pub fn named(name: &str) -> Result<Self> {
        let good = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        ensure!(
            (1..=40).contains(&name.len()) && name.chars().all(good) && !name.starts_with('-'),
            "a move's name has up to 40 small letters, digits and hyphens"
        );
        Ok(Self { name: name.into(), folder: home()?.join(name) })
    }

    /// All there are on this computer.
    pub fn all() -> Result<Vec<Self>> {
        let folders = match fs::read_dir(home()?) {
            Err(why) if why.kind() == ErrorKind::NotFound => return Ok(vec![]),
            folders => folders?,
        };
        let mut names: Vec<_> = folders.filter_map(|folder| folder.ok()?.file_name().into_string().ok()).collect();
        names.sort();
        Ok(names.iter().filter_map(|name| Self::named(name).ok()).filter(|one| one.events().is_ok()).collect())
    }

    fn events(&self) -> Result<String> {
        fs::read_to_string(self.folder.join("events")).with_context(|| format!("no move is called {}", self.name))
    }

    /// Runs `touchdown WORDS` for this move, which writes down what happens. What was written of an earlier one goes if
    /// this one is `new`.
    pub fn run(&self, words: &[String], new: bool, began: &Value) -> Result<()> {
        DirBuilder::new().recursive(true).mode(0o700).create(&self.folder)?;
        let file = |name: &str| OpenOptions::new().append(true).create(true).mode(0o600).open(self.folder.join(name));
        let (mut events, errors) = (file("events")?, file("errors")?);
        // The program that runs has the only open file with this lock, so it is gone when the program is, however it ends.
        // Somebody who looks whether it runs has the lock for a moment too.
        let mut tries = 0;
        while let Err(why) = events.try_lock() {
            ensure!(matches!(why, TryLockError::WouldBlock), "locking the events: {why}");
            ensure!(tries < 5, "{} is still going on: `stop` ends it, and `moves` tells where it stands", self.name);
            tries += 1;
            std::thread::sleep(Duration::from_millis(40));
        }
        let orders = self.folder.join("orders");
        match fs::remove_file(&orders) {
            Err(why) if why.kind() != ErrorKind::NotFound => return Err(why.into()),
            _ => {}
        }
        let made = Command::new("mkfifo").args(["-m", "600"]).arg(&orders).status().context("running mkfifo")?;
        ensure!(made.success(), "the pipe for the orders could not be made");
        // It can write to its own pipe as well, which therefore never ends.
        let orders = OpenOptions::new().read(true).write(true).open(orders)?;
        if new {
            events.set_len(0)?;
            errors.set_len(0)?;
        }
        writeln!(events, "{began}")?;
        let mut run = Command::new(std::env::current_exe()?);
        run.args(words).stdin(orders).stdout(events).stderr(errors);
        // In a session of its own, so that it goes on when the terminal is closed in which it was begun.
        // SAFETY: setsid may be called between fork and exec, and touches no memory of this program.
        unsafe { run.pre_exec(|| if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }) };
        let mut child = run.spawn().context("starting this program once more")?;
        // Somebody has to hear that it ended.
        std::thread::spawn(move || child.wait());
        Ok(())
    }

    /// Whether the program goes on that does what this move needs.
    pub fn runs(&self) -> bool {
        let events = File::open(self.folder.join("events"));
        events.is_ok_and(|events| matches!(events.try_lock_shared(), Err(TryLockError::WouldBlock)))
    }

    /// Gives an order, and waits until the move has taken it on.
    pub async fn order(&self, order: &str) -> Result<()> {
        plain(order)?;
        // With a space before it, `land` would not look like that to those who ask a person first.
        ensure!(!order.is_empty() && order.trim() == order, "an order begins and ends with a letter");
        ensure!(order.len() <= LONGEST, "an order has up to {LONGEST} letters");
        let answers = || -> Result<Vec<bool>> {
            let events = self.events()?;
            let events = events.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
            let ours = events.filter(|event| event["order"] == order);
            Ok(ours.map(|event| event["event"] == "ordered").collect())
        };
        let before = answers()?.len();
        ensure!(self.runs(), "{} does not go on any more", self.name);
        let orders = OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(self.folder.join("orders"));
        orders.and_then(|mut orders| orders.write_all(format!("{order}\n").as_bytes())).context("giving the order")?;
        // It may just be making a copy of a disk, or not be ready yet.
        for _ in 0..400 {
            if let Some(taken) = answers()?.get(before) {
                ensure!(taken, "`{order}` was not done, as something else goes on");
                return Ok(());
            }
            ensure!(self.runs(), "{} has ended meanwhile", self.name);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!("`{order}` was given, but nothing has come of it yet: see where it stands with `wait`")
    }

    pub fn stand(&self) -> Result<Stand> {
        // In this order: if it ends in between, its last words are read.
        let runs = self.runs();
        let events = self.events()?;
        // The last line may still be on its way.
        let events = events.lines().filter_map(|line| serde_json::from_str(line).ok());
        let mut stand = Stand::of(events);
        stand.runs = runs;
        if !runs && !stand.failed && stand.serves.is_none() {
            // It did not come to say why.
            let errors = fs::read_to_string(self.folder.join("errors")).unwrap_or_default();
            let last: Vec<&str> = errors.lines().rev().take(5).collect();
            stand.since.extend(last.into_iter().rev().map(String::from));
        }
        Ok(stand)
    }

    /// What a person needs to know to say whether this may land now, or why it cannot. That is also what they say yes to:
    /// if anything of it changes, they are asked again.
    pub fn before_landing(&self) -> Result<String> {
        let stand = self.stand()?;
        ensure!(stand.runs && !stand.settling && !stand.stopping, "{}", stand.in_words());
        ensure!(!stand.landing && stand.serves.is_none(), "{} is landing, or has landed", self.name);
        ensure!(!stand.rehearsing, "a rehearsal goes on");
        let Some(passed) = &stand.passed else {
            bail!("a landing needs a rehearsal that passed, with all fixes in it");
        };
        let mut words = format!(
            "Land {}? {} is closed, and its copy on Virtax takes its place. People wait for some seconds meanwhile. \
             Rehearsal {} passed: the copy had all that the old server has, {:.1} s after it got its disk.",
            self.name,
            stand.server,
            passed["number"],
            passed["up_seconds"].as_f64().unwrap_or_default()
        );
        for fix in &stand.fixes {
            words += &format!("\nChanged on the copy by: {fix}");
        }
        for check in &stand.checks {
            words += &format!("\nRun on the copy to see that it is well: {check}");
        }
        if !stand.open.is_empty() {
            words += &format!("\nPorts that everyone can reach then: {}", stand.open.join(", "));
        }
        // What comes from the server is last, so that nothing can stand behind it.
        let found: Vec<_> =
            passed["found"].as_array().into_iter().flatten().filter_map(|found| found["what"].as_str()).collect();
        for finding in found.iter().take(10) {
            words += &format!("\nThe rehearsal notes: {}", one_line(finding));
        }
        if found.len() > 10 {
            words += &format!("\nAnd it notes {} more things", found.len() - 10);
        }
        Ok(words)
    }
}

/// What a server says of itself must not look like more than one line of a question.
fn one_line(words: &str) -> String {
    words.chars().map(|c| if hides(c) { ' ' } else { c }).take(300).collect()
}

impl Stand {
    fn of(events: impl Iterator<Item = Value>) -> Self {
        let mut stand = Self::default();
        let mut progress = None;
        for event in events {
            stand.hear(&event);
            if event["event"] == "progress" {
                // The last one tells what the others did.
                progress = in_words(&event);
            } else if let Some(words) = in_words(&event) {
                stand.since.extend(progress.take());
                stand.since.push(words);
            }
        }
        stand.since.extend(progress);
        stand
    }

    fn hear(&mut self, event: &Value) {
        let text = |key: &str| event[key].as_str().unwrap_or_default();
        match text("event") {
            "began" => {
                *self = Self::default();
                self.server = text("server").into();
                let texts = |key: &str| {
                    event[key].as_array().into_iter().flatten().filter_map(|text| Some(text.as_str()?.into()))
                };
                (self.open, self.checks) = (texts("open").collect(), texts("checks").collect());
            }
            "again" => {
                (self.failed, self.settling) = (false, true);
                self.since.clear();
            }
            "ordered" => {
                self.since.clear();
                match text("order").split_once(' ').unwrap_or((text("order"), "")) {
                    ("rehearse", _) => (self.rehearsing, self.passed) = (true, None),
                    ("fix", words) => {
                        self.fixes.push(words.into());
                        self.passed = None;
                    }
                    ("land", _) => self.landing = true,
                    ("stop", _) => self.stopping = true,
                    _ => {}
                }
            }
            "ready" => self.ready = true,
            "progress" => {
                self.done = event["done"].as_f64().unwrap_or_default() / event["of"].as_f64().unwrap_or(1.0).max(1.0)
            }
            "copied" => self.copied = true,
            "rehearsed" => {
                self.rehearsing = false;
                self.passed = (event["passed"] == true).then(|| event.clone());
            }
            "removed" => (self.removed, self.settling) = (!event["things"].is_null(), false),
            "went_around" => self.landing = false,
            "landed" => (self.landing, self.serves) = (false, Some("new".into())),
            "settled" => {
                (self.unsettled, self.landing, self.settling) = (false, false, false);
                self.serves = Some(text("server").into());
            }
            "unsettled" => (self.landing, self.unsettled) = (false, true),
            // How a landing ended in the middle of which it failed, `settle` finds out.
            "failed" => (self.failed, self.settling, self.rehearsing) = (true, false, false),
            _ => {}
        }
    }

    /// Whether something goes on that is worth waiting for.
    pub fn busy(&self) -> bool {
        // After a landing it still takes away what it needed.
        self.runs
            && (!self.copied
                || self.rehearsing
                || self.landing
                || self.stopping
                || self.settling
                || self.serves.is_some())
    }

    /// Where it stands and what can come next, as a sentence or two.
    pub fn in_words(&self) -> String {
        if self.runs && self.settling {
            return "It is being found out how it ended, or cleared away.".into();
        }
        if self.unsettled {
            return "A landing was cut off, and nobody serves until `settle` has found out how it ended.".into();
        }
        match (self.serves.as_deref(), self.runs) {
            (Some("new"), true) => {
                return "It has landed: the new server serves. The rest is being cleared away.".into();
            }
            (Some("new"), false) => return "It has landed: the new server serves.".into(),
            (Some(_), _) => return "The old server serves, and nothing of the move is left.".into(),
            (None, false) if self.landing => {
                return "It ended in the middle of a landing. `settle` finds out which server serves.".into();
            }
            // Somebody else began it, or on another computer, and `settle` failed.
            (None, false) if self.server.is_empty() => {
                return "That did not get to its end, so which server serves is not known here. `settle` finds out."
                    .into();
            }
            (None, false) if self.removed => return "It has ended. The old server serves, as before.".into(),
            (None, false) => {
                return "It has ended, and the old server serves, as before. `abort` removes what it may have left on Virtax."
                    .into();
            }
            (None, true) => {}
        }
        if self.stopping {
            "It is being stopped, and the old server goes on.".into()
        } else if self.landing {
            "It is landing.".into()
        } else if !self.ready {
            "It has what it needs made on Virtax.".into()
        } else if !self.copied {
            format!(
                "The disk is copied for the first time, {:.0}% so far. People are served meanwhile.",
                100.0 * self.done
            )
        } else if self.rehearsing {
            "A rehearsal goes on.".into()
        } else if self.passed.is_some() {
            "The copy is kept up to date, and the last rehearsal passed: it can land.".into()
        } else {
            "The copy is kept up to date. The next step is a rehearsal.".into()
        }
    }
}

#[cfg(test)]
#[path = "moves_tests.rs"]
mod tests;

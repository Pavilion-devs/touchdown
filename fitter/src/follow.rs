//! The new server's PostgreSQL follows the old one's until it is told to take over.
//!
//! This copy starts before the landing, and its first start only goes as far as the network, PostgreSQL and this program.
//! That PostgreSQL asks another one for its log, by a socket that this program listens at. What the two say goes along by the
//! receiver to the agent on the old server, which speaks with the old one (`agent/src/follow.rs`).
//!
//! When the old server is closed, the agent says where its log ends. Once all of it is here, PostgreSQL takes over, and
//! everything else starts as with any other start. Nobody can reach this server before `touchdown` lets them, and it reaches
//! nobody but the receiver. So whatever goes wrong here, it is one that never served.

use std::fs;
use std::io::{BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use touchdown_wire::follow::{self, Message, Place};
use touchdown_wire::postgres::{Cluster, Session, place};

use crate::fit::FOLLOW;
use crate::serial;

/// Where PostgreSQL finds the old one.
pub const SOCKETS: &str = "/run/touchdown-follow";
/// As long as this is there, a start of the system goes no further than to the database. It is gone with the next start.
pub const FIRST: &str = "/run/systemd/system.control/default.target";
/// What would start with it, by whatever name it goes, and is not to yet.
pub const NOT_YET: [&str; 2] =
    ["/run/systemd/system.control/default.target.wants", "/run/systemd/system.control/default.target.requires"];
/// How often the agent hears how far this one is.
const BEAT: Duration = Duration::from_millis(500);
/// How long the rest of the log may take. The old server has been closed since before that.
const LONGEST: Duration = Duration::from_secs(20);

#[derive(Debug, Serialize, Deserialize)]
pub struct Settings {
    pub place: Place,
    /// Such as `15-main`.
    pub cluster: String,
    /// What a start of this server goes for.
    pub target: String,
    /// What the user lets run before that.
    pub early: Vec<String>,
}

#[derive(Default)]
struct Line {
    over: AtomicBool,
    /// The way to the agent, while there is one. Whoever writes to it holds this for as long as that takes.
    out: Mutex<Option<TcpStream>>,
    /// The same way, for whoever wants to end it.
    way: Mutex<Option<TcpStream>>,
    /// The PostgreSQL here that asks for the log, and in which call.
    database: Mutex<Option<(u32, UnixStream)>>,
    calls: AtomicU32,
}

/// Where the old server's log ends.
struct End {
    /// Up to where it has to be here. What is there may be half of something that nobody was told of.
    all: String,
    /// The end of the last thing that was written. Before it is all that anybody was told of.
    last: String,
}

/// Comes back when this server has taken over, and all else is on its way.
pub fn follow(path: &str) -> Result<Value> {
    let settings: Settings = serde_json::from_slice(&fs::read(path).context(path.to_owned())?)?;
    fs::create_dir_all(SOCKETS)?;
    let socket = Path::new(SOCKETS).join(".s.PGSQL.5432");
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)?;
    // Everybody on this server runs as somebody whom the old one's administrator let in.
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o777))?;

    let line = Line::default();
    let (ends, end) = mpsc::channel();
    let taken = thread::scope(|scope| {
        scope.spawn(|| line.let_in(&listener));
        scope.spawn(|| line.tell(&settings.cluster));
        scope.spawn(|| {
            while !line.over.load(Ordering::Acquire) {
                // It is not there yet, or no longer. The database takes no harm, and asks again for what it lacks.
                let _ = line.call(&settings.place, &ends);
                line.hang_up();
                thread::sleep(Duration::from_millis(200));
            }
        });
        let end: End = end.recv()?;
        let began = Instant::now();
        let taken = take_over(&settings, &end).context("PostgreSQL did not take over");
        let said = match &taken {
            Ok(()) => json!({"event": "taken", "seconds": began.elapsed().as_secs_f32()}),
            Err(why) => json!({"event": "failed", "why": format!("{why:#}")}),
        };
        line.over.store(true, Ordering::Release);
        line.hang_up();
        // So that nobody waits for another call of the database, which has nobody to ask any more.
        let _ = UnixStream::connect(&socket);
        serial::say(&said)?;
        taken.map(|()| said)
    });
    let _ = fs::remove_dir_all(SOCKETS);
    taken
}

/// The PostgreSQL of this server, once it answers.
fn session(cluster: &str) -> Result<Session> {
    let all = Cluster::all()?;
    let own = all.iter().find(|one| one.name == cluster).with_context(|| format!("{cluster} does not run"))?;
    Ok(own.session()?)
}

/// Waits until all has started that this first start goes for. Any other one is to be whole, and so is the rest of this one.
fn no_longer_first() -> Result<()> {
    let began = Instant::now();
    // Whatever is not there by then only costs time in the landing.
    while began.elapsed() < Duration::from_secs(30) {
        if Command::new("systemctl").args(["is-active", "--quiet", FOLLOW[0]]).status()?.success() {
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }
    let _ = fs::remove_file(FIRST);
    for folder in NOT_YET {
        let _ = fs::remove_dir_all(folder);
    }
    // Now, as nobody waits for it yet.
    let ran = Command::new("systemctl").arg("daemon-reload").output()?;
    ensure!(ran.status.success(), "systemctl daemon-reload: {}", String::from_utf8_lossy(&ran.stderr).trim());
    Ok(())
}

/// Has PostgreSQL take over as soon as it has the log up to `end`, and starts everything else.
fn take_over(settings: &Settings, end: &End) -> Result<()> {
    let at = |end: &str| place(end).with_context(|| format!("{end} is no place in a log"));
    let (all, last) = (at(&end.all)?, at(&end.last)?);
    let mut session = session(&settings.cluster)?;
    let began = Instant::now();
    let mut until = |what: &str, question: &str, there: &dyn Fn(&str) -> bool| loop {
        let answer = session.one(question)?;
        if there(&answer) {
            return anyhow::Ok(());
        }
        ensure!(began.elapsed() < LONGEST, "{what}: after {} s it still was {answer}", LONGEST.as_secs());
        thread::sleep(Duration::from_millis(1));
    };
    // What it has is on its disk. It does not have to have worked through it, as it does so before it takes over.
    let has = |answer: &str| place(answer).is_some_and(|has| has >= all);
    until("the log up to its end", "select coalesce(pg_last_wal_receive_lsn()::text, '')", &has)?;
    // Its own way to wait for that looks only ten times a second.
    until("the word to take over", "select pg_promote(false)", &|answer| answer == "t")?;
    until("the end of following", "select pg_is_in_recovery()", &|answer| answer == "f")?;
    // This stays as it was at that moment, and says what the database has really taken in.
    let did = session.one("select coalesce(pg_last_wal_replay_lsn()::text, '')")?;
    ensure!(place(&did).is_some_and(|did| did >= last), "it took in the log up to {did} only, and not to {}", end.last);
    if !settings.early.is_empty() {
        // One that failed too often, as it could not write before, would not be started any more.
        Command::new("systemctl").arg("reset-failed").args(&settings.early).output()?;
    }
    let ran = Command::new("systemctl").args(["start", "--no-block", &settings.target]).output()?;
    ensure!(ran.status.success(), "the start of all else: {}", String::from_utf8_lossy(&ran.stderr).trim());
    Ok(())
}

impl Line {
    /// Speaks with the agent until the line breaks. It says once where the log ends, for this one to take over there. The
    /// line stays then, as the last of the log may still be on its way.
    fn call(&self, to: &Place, ends: &mpsc::Sender<End>) -> Result<()> {
        let stream = TcpStream::connect_timeout(&to.at, Duration::from_secs(2))?;
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        (&stream).write_all(to.word.as_bytes())?;
        let mut from = BufReader::with_capacity(256 << 10, stream.try_clone()?);
        // One that called before has to call again, as the old one knows nothing of it.
        self.end_database();
        *self.way.lock().unwrap() = Some(stream.try_clone()?);
        *self.out.lock().unwrap() = Some(stream);
        loop {
            match follow::read(&mut from)? {
                Message::Bytes(call, bytes) => {
                    // Nobody has to wait for this who wants to end the call.
                    let to = {
                        let database = self.database.lock().unwrap();
                        let this = database.as_ref().filter(|(own, _)| *own == call);
                        this.and_then(|(_, to)| to.try_clone().ok())
                    };
                    // If it is gone, the agent is told so already.
                    let _ = to.map(|mut to| to.write_all(&bytes));
                }
                Message::End(call) => self.end_call(call),
                Message::Word(word) => {
                    let word: Value = serde_json::from_slice(&word)?;
                    if let (Some(all), Some(last)) = (word["take"].as_str(), word["last"].as_str()) {
                        ends.send(End { all: all.to_owned(), last: last.to_owned() })?;
                    }
                }
                Message::Call(_) => bail!("the agent calls nobody here"),
            }
        }
    }

    /// Lets the database here call the old one, by one call at a time.
    fn let_in(&self, listener: &UnixListener) {
        thread::scope(|scope| {
            for stream in listener.incoming().flatten() {
                if self.over.load(Ordering::Acquire) {
                    return;
                }
                let Ok(mut from) = stream.try_clone() else { continue };
                self.end_database();
                let call = self.calls.fetch_add(1, Ordering::Relaxed);
                *self.database.lock().unwrap() = Some((call, stream));
                let called = self.write(&Message::Call(call));
                scope.spawn(move || {
                    let mut bytes = vec![0; 64 << 10];
                    while called.is_ok()
                        && let Ok(some @ 1..) = from.read(&mut bytes)
                        && self.write(&Message::Bytes(call, bytes[..some].to_vec())).is_ok()
                    {}
                    // Without this it would wait for an answer that nobody gives.
                    let _ = from.shutdown(Shutdown::Both);
                    let _ = self.write(&Message::End(call));
                });
            }
        });
    }

    /// Tells the agent how far the database here is, for as long as it follows.
    fn tell(&self, cluster: &str) {
        const HOW_FAR: &str = "select coalesce(pg_last_wal_receive_lsn()::text, ''), \
            coalesce(pg_last_wal_replay_lsn()::text, ''), \
            exists (select from pg_stat_wal_receiver where status = 'streaming')";
        let mut asked: Option<Session> = None;
        let mut first = true;
        while !self.over.load(Ordering::Acquire) {
            // It lets nobody in before it has worked through what its disk had at first.
            let far = asked.take().map_or_else(|| session(cluster), Ok).and_then(|mut session| {
                // The start as far as the database is over with this, and before the agent hears that it could take over.
                if first {
                    no_longer_first()?;
                    first = false;
                }
                let far = session.ask(HOW_FAR)?.pop().context("no answer")?;
                asked = Some(session);
                Ok(far)
            });
            let word = match far.as_deref() {
                Ok([at, applied, streaming]) => {
                    json!({"at": at, "applied": applied, "streaming": streaming == "t"})
                }
                _ => json!({"streaming": false}),
            };
            let _ = self.write(&Message::Word(word.to_string().into_bytes()));
            thread::sleep(BEAT);
        }
    }

    fn write(&self, message: &Message) -> Result<()> {
        match self.out.lock().unwrap().as_mut() {
            Some(to) => Ok(follow::write(to, message)?),
            None => bail!("there is no way to the old server at the moment"),
        }
    }

    fn end_database(&self) {
        if let Some((_, database)) = self.database.lock().unwrap().take() {
            let _ = database.shutdown(Shutdown::Both);
        }
    }

    /// The same, if it is still this call.
    fn end_call(&self, call: u32) {
        if let Some((_, database)) = self.database.lock().unwrap().take_if(|(own, _)| *own == call) {
            let _ = database.shutdown(Shutdown::Both);
        }
    }

    fn hang_up(&self) {
        if let Some(way) = self.way.lock().unwrap().take() {
            let _ = way.shutdown(Shutdown::Both);
        }
        self.end_database();
        *self.out.lock().unwrap() = None;
    }
}

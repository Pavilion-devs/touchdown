//! Has the new server's PostgreSQL follow the one on this server, so that in the pause it only has to take over.
//!
//! A session with the database here holds a slot for replication, which keeps the log for the new one. It is of the kind that
//! ends with its session. So however this agent ends, and also when the server loses its power, nothing of it stays.
//!
//! The new PostgreSQL gets the log by way of the receiver (`receiver/src/joined.rs`). To the one here that is a program on
//! this server which speaks with it by its own socket and as its own user.

use std::io::{BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use touchdown_wire::follow::{self, Message};
use touchdown_wire::postgres::{Cluster, Session, place};
use touchdown_wire::seal::{self, Key, Seal};

use crate::server::Server;
use crate::watch::Watch;

/// How much of the log the new database may still lack when a landing begins. It gets that while people are served.
const LITTLE: u64 = 16 << 20;
/// For how long the follower may say nothing.
const SILENCE: Duration = Duration::from_secs(5);

/// What follows ended before the landing did, and the old server goes on. So something else can be tried.
#[derive(Debug)]
pub struct NotNow;

impl std::fmt::Display for NotNow {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        to.write_str("the new database could not take over")
    }
}

pub struct Following {
    session: Session,
    slot: String,
    watch: Watch,
    line: Arc<Line>,
    /// Until where the log is no longer kept for the new one.
    let_go: u64,
    /// Whether `touchdown` was told that the new one is there.
    told: bool,
}

/// What the thread that speaks with the new server shares with the rest.
struct Line {
    cluster: Cluster,
    key: Key,
    to: Vec<SocketAddr>,
    over: AtomicBool,
    /// The way to the follower, while there is one.
    out: Mutex<Option<Seal<TcpStream>>>,
    /// What the follower said last, and when.
    heard: Mutex<Option<(Value, Instant)>>,
}

impl Following {
    /// Begins to keep the log, and to look at which files change. The copy that is to follow has to be made after this.
    pub fn begin(server: &Server, to: &[SocketAddr], key: &Key) -> Result<Self> {
        let mut all = Cluster::all().context("looking for PostgreSQL")?;
        ensure!(
            all.len() == 1,
            "{} clusters of PostgreSQL run here as Debian and Ubuntu set them up, and one is what can be followed",
            all.len()
        );
        let cluster = all.remove(0);
        let mut session = cluster.session().context("asking PostgreSQL")?;
        possible(&mut session)?;
        let slot = format!("touchdown_{}", std::process::id());
        let made = format!("select pg_create_physical_replication_slot('{slot}', true, true)");
        session.one(&made).context("having PostgreSQL keep its log")?;
        // What confirms something here must not wait for a server that the fence keeps away.
        session.ask("set synchronous_commit = local")?;
        let watch = Watch::begin(server, &cluster.data)?;
        let line = Arc::new(Line {
            cluster,
            key: follow::key(key),
            to: to.to_vec(),
            over: AtomicBool::new(false),
            out: Mutex::new(None),
            heard: Mutex::new(None),
        });
        let speaks = Arc::clone(&line);
        thread::spawn(move || speaks.speak());
        Ok(Self { session, slot, watch, line, let_go: 0, told: false })
    }

    /// To be called now and then: answers whether the new one has just come to be as good as there. Fails when it can no longer
    /// become what this one is.
    pub fn has_come(&mut self) -> Result<bool> {
        self.check()?;
        let before = self.told;
        self.told |= self.is_near().is_ok();
        Ok(self.told && !before)
    }

    pub fn check(&mut self) -> Result<()> {
        self.watch.check()?;
        let Some((said, _)) = self.line.heard.lock().unwrap().clone() else {
            return Ok(());
        };
        let has = said["at"].as_str().and_then(place).unwrap_or(0);
        // Each time it is a call to the database, so not for every little.
        if has > self.let_go + (1 << 20) {
            let at = said["at"].as_str().unwrap_or_default();
            // Whoever sent this is the new server, but it is no part of a question before it was read as a place.
            ensure!(at.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'/'), "{at} is no place in the log");
            let moved = format!("select pg_replication_slot_advance('{}', '{at}')", self.slot);
            self.session.ask(&moved).context("having PostgreSQL let go of its log")?;
            self.let_go = has;
        }
        Ok(())
    }

    /// Whether the new one is as good as there, so that it can take over in a moment.
    pub fn is_near(&mut self) -> Result<()> {
        self.check()?;
        let heard = self.line.heard.lock().unwrap().clone();
        let (said, when) = heard.context("the new server has not been heard of yet")?;
        ensure!(when.elapsed() < SILENCE, "nothing was heard of the new server for {} s", when.elapsed().as_secs());
        ensure!(said["streaming"] == true, "the new database does not follow the old one at the moment");
        let ends = self.session.one("select pg_current_wal_flush_lsn()")?;
        let (ends, has) = (place(&ends).unwrap_or(u64::MAX), said["applied"].as_str().and_then(place).unwrap_or(0));
        let lacks = ends.saturating_sub(has);
        ensure!(lacks < LITTLE, "the new database is still {} MiB behind the old one", lacks >> 20);
        Ok(())
    }

    /// Has the new one take over, once it has all that anybody was told of. The fence has to be up. Answers where the log ended.
    pub fn hand_over(&mut self) -> Result<String> {
        // This is on the disk when it is answered, and so is all that was written before it, also what somebody was told of
        // before it was there, as with `synchronous_commit` off.
        self.session.ask("select pg_logical_emit_message(true, 'touchdown', 'the old server ends here')")?;
        let end = self.session.one("select pg_current_wal_flush_lsn()")?;
        ensure!(place(&end).is_some(), "PostgreSQL does not say where its log ends");
        self.line.say(&json!({"take": end})).context("telling the new server")?;
        // The database took part in all that until now, and files did not.
        self.watch.check()?;
        Ok(end)
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        self.line.over.store(true, Ordering::Release);
        self.line.hang_up();
    }
}

/// Fails when this database cannot be followed, or not with all that it has.
fn possible(session: &mut Session) -> Result<()> {
    let version = session.one("show server_version_num")?.parse::<u32>().unwrap_or(0) / 10_000;
    ensure!(version >= 12, "PostgreSQL {version} is too old for this, which 12 is not");
    ensure!(session.one("select pg_is_in_recovery()")? == "f", "this PostgreSQL follows another one itself");
    ensure!(session.one("show wal_level")? != "minimal", "this PostgreSQL's log is too short, as wal_level is minimal");
    let logical = session.one("select count(*) from pg_replication_slots where slot_type = 'logical'")?;
    ensure!(
        logical == "0",
        "others follow this PostgreSQL by {logical} logical slots, which the new one would not have"
    );
    let elsewhere = session.one("select count(*) from pg_tablespace where spcname !~ '^pg_'")?;
    ensure!(elsewhere == "0", "{elsewhere} tablespaces of this PostgreSQL are outside of its own folder");
    for setting in ["max_wal_senders", "max_replication_slots"] {
        ensure!(
            session.one(&format!("show {setting}"))? != "0",
            "this PostgreSQL lets nobody follow it: {setting} is 0"
        );
    }
    Ok(())
}

impl Line {
    /// Speaks with the new server, and calls it again whenever that ends, until all of it is over.
    fn speak(self: Arc<Self>) {
        while !self.over.load(Ordering::Acquire) {
            // That it does not work shows in that nothing is heard, and the reason matters to nobody before that.
            let _ = self.call();
            self.hang_up();
            thread::sleep(Duration::from_millis(200));
        }
    }

    fn call(self: &Arc<Self>) -> Result<()> {
        let connect = |at: &SocketAddr| TcpStream::connect_timeout(at, Duration::from_secs(5)).ok();
        let stream = self.to.iter().find_map(connect).context("the receiver is not there")?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        let (mut from, to) = seal::call(BufReader::new(stream.try_clone()?), stream.try_clone()?, &self.key)?;
        // It speaks up once a second. But it may be some minutes until its machine has started.
        stream.set_read_timeout(Some(Duration::from_secs(300)))?;
        *self.out.lock().unwrap() = Some(to);
        if self.over.load(Ordering::Acquire) {
            return Ok(());
        }
        // What the new PostgreSQL has called here.
        let mut database: Option<UnixStream> = None;
        let ended = loop {
            let message = match follow::read(&mut from) {
                Ok(message) => message,
                Err(why) => break Err(why.into()),
            };
            match message {
                Message::Call => {
                    database.take().map(|before| before.shutdown(Shutdown::Both));
                    match self.cluster.call().and_then(|stream| Ok((stream.try_clone()?, stream))) {
                        Ok((stream, answers)) => {
                            database = Some(stream);
                            let line = Arc::clone(self);
                            thread::spawn(move || line.pass_on(answers));
                        }
                        // It tries again after a moment.
                        Err(_) => self.write(&Message::End)?,
                    }
                }
                Message::Bytes(bytes) => {
                    // If that one ended, the other side is told so already.
                    let _ = database.as_mut().map(|to| to.write_all(&bytes));
                }
                Message::End => drop(database.take().map(|before| before.shutdown(Shutdown::Both))),
                Message::Word(word) => {
                    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
                    let word = serde_json::from_slice(&word)?;
                    *self.heard.lock().unwrap() = Some((word, Instant::now()));
                }
            }
        };
        database.map(|before| before.shutdown(Shutdown::Both));
        ended
    }

    /// Passes on what the database here says to the new one.
    fn pass_on(&self, mut from: UnixStream) {
        let mut bytes = vec![0; 256 << 10];
        while let Ok(some @ 1..) = from.read(&mut bytes) {
            if self.write(&Message::Bytes(bytes[..some].to_vec())).is_err() {
                // The line is gone, and with it the call that this belongs to.
                let _ = from.shutdown(Shutdown::Both);
                return;
            }
        }
        let _ = self.write(&Message::End);
    }

    fn write(&self, message: &Message) -> Result<()> {
        match self.out.lock().unwrap().as_mut() {
            Some(to) => Ok(follow::write(to, message)?),
            None => bail!("there is no way to the new server at the moment"),
        }
    }

    fn say(&self, word: &Value) -> Result<()> {
        self.write(&Message::Word(word.to_string().into_bytes()))
    }

    fn hang_up(&self) {
        if let Some(to) = self.out.lock().unwrap().take() {
            let _ = to.get_ref().shutdown(Shutdown::Both);
        }
    }
}

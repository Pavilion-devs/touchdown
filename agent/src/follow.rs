//! Has the new server's PostgreSQL follow the one on this server, so that in the pause it only has to take over.
//!
//! A session with the database here holds a slot for replication, which keeps the log for the new one. It is of the kind that
//! ends with its session. So however this agent ends, and also when the server loses its power, nothing of it stays.
//!
//! The new PostgreSQL gets the log by way of the receiver (`receiver/src/joined.rs`). To the one here that is a program on
//! this server which speaks with it by its own socket and as its own user.

use std::ffi::CString;
use std::io::{BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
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

/// The others who follow this PostgreSQL, or make a copy of it at the moment. Ours says its name as it comes (`fitter/src/fit.rs`).
const OTHERS: &str = "select count(*) from pg_stat_replication where application_name <> 'touchdown'";
/// How much of the log the new database may still lack when a landing begins. It gets that while people are served.
const LITTLE: u64 = 16 << 20;
/// For how long the follower may say nothing.
const SILENCE: Duration = Duration::from_secs(5);
/// How much of its log this server keeps for the new one at the most, or a quarter of the room on its disk if that is less.
const KEPT: u64 = 4 << 30;
/// How long the new one may take until it is there for the first time.
const COMES: Duration = Duration::from_secs(900);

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
    asked: Instant,
    began: Instant,
    /// Whether `touchdown` was told that the new one is there.
    told: bool,
}

/// What the thread that speaks with the new server shares with the rest.
struct Line {
    cluster: Cluster,
    key: Key,
    to: Vec<SocketAddr>,
    over: AtomicBool,
    /// The way to the follower, while there is one. Whoever writes to it holds this for as long as that takes.
    out: Mutex<Option<Seal<TcpStream>>>,
    /// The same way, for whoever wants to end it.
    way: Mutex<Option<TcpStream>>,
    /// What the follower said last, and when.
    heard: Mutex<Option<(Value, Instant)>>,
    /// Why the log is no longer kept, if it was too much.
    ended: Mutex<Option<String>>,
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
        // Another one each time, as the last one goes only once PostgreSQL has seen that nobody asks for it any more.
        static MADE: AtomicU32 = AtomicU32::new(0);
        let slot = format!("touchdown_{}_{}", std::process::id(), MADE.fetch_add(1, Ordering::Relaxed));
        let made = format!("select lsn from pg_create_physical_replication_slot('{slot}', true, true)");
        let from = session.one(&made).context("having PostgreSQL keep its log")?;
        let let_go = place(&from).context("PostgreSQL does not say from where on it keeps its log")?;
        // What confirms something here must not wait for a server that the fence keeps away.
        session.ask("set synchronous_commit = local")?;
        let watch = Watch::begin(server, &cluster.data)?;
        let most = KEPT.min(room(&cluster.data.join("pg_wal"))? / 4);
        let line = Arc::new(Line {
            cluster,
            key: follow::key(key),
            to: to.to_vec(),
            over: AtomicBool::new(false),
            out: Mutex::new(None),
            way: Mutex::new(None),
            heard: Mutex::new(None),
            ended: Mutex::new(None),
        });
        let (speaks, guards, kept) = (Arc::clone(&line), Arc::clone(&line), slot.clone());
        thread::spawn(move || speaks.speak());
        thread::spawn(move || guards.guard(&kept, most));
        let now = Instant::now();
        Ok(Self { session, slot, watch, line, let_go, asked: now, began: now, told: false })
    }

    /// To be called now and then: answers whether the new one has just come to be as good as there. Fails when it can no longer
    /// become what this one is.
    pub fn has_come(&mut self) -> Result<bool> {
        self.check()?;
        let before = self.told;
        self.told |= self.is_near().is_ok();
        Ok(self.told && !before)
    }

    fn check(&mut self) -> Result<()> {
        self.watch.check()?;
        ensure!(self.told || self.began.elapsed() < COMES, "the new server did not come within {} s", COMES.as_secs());
        if let Some(why) = self.line.ended.lock().unwrap().clone() {
            bail!(why);
        }
        if self.asked.elapsed() > SILENCE {
            self.asked = Instant::now();
            let kept = format!("select count(*) from pg_replication_slots where slot_name = '{}'", self.slot);
            ensure!(self.session.one(&kept)? == "1", "PostgreSQL no longer keeps its log for the new server");
        }
        let Some((said, _)) = self.line.heard.lock().unwrap().clone() else {
            return Ok(());
        };
        // If it has to ask again, it asks for what it has not worked through.
        let has = said["applied"].as_str().and_then(place).unwrap_or(0);
        // Each time it is a call to the database, so not for every little.
        if has > self.let_go + (1 << 20) {
            let at = said["applied"].as_str().unwrap_or_default();
            // Whoever sent this is the new server, but it is no part of a question before it was read as a place.
            ensure!(at.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'/'), "{at} is no place in the log");
            let moved = format!("select pg_replication_slot_advance('{}', '{at}')", self.slot);
            self.session.ask(&moved).context("having PostgreSQL let go of its log")?;
            self.let_go = has;
        }
        Ok(())
    }

    /// To be asked right before the fence goes up. Fails if the new one could not take over at once with all there is.
    pub fn is_ready(&mut self) -> Result<()> {
        self.watch.look_again()?;
        ensure!(self.session.one(OTHERS)? == "0", "others follow this PostgreSQL by now");
        self.is_near()
    }

    /// After the fence went up somebody may still have written to a file, and told people of it before.
    pub fn is_all(&mut self) -> Result<()> {
        self.watch.check()
    }

    /// Whether the new one is as good as there, so that it can take over in a moment.
    fn is_near(&mut self) -> Result<()> {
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
        let last = "select pg_logical_emit_message(true, 'touchdown', 'the old server ends here')";
        let last = self.session.one(last)?;
        // This is behind it, and may be in the middle of something that others only began to write.
        let end = self.session.one("select pg_current_wal_flush_lsn()")?;
        ensure!(place(&last).zip(place(&end)).is_some(), "PostgreSQL does not say where its log ends");
        self.line.say(&json!({"take": end, "last": last})).context("telling the new server")?;
        // The database took part in all that until now, and files did not. The new server is busy meanwhile.
        self.watch.look_again()?;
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
    for setting in ["fsync", "full_page_writes"] {
        let on = session.one(&format!("show {setting}"))? == "on";
        ensure!(on, "a copy of this PostgreSQL's disk is no use while it runs with {setting} off");
    }
    ensure!(session.one("show wal_level")? != "minimal", "this PostgreSQL's log is too short, as wal_level is minimal");
    let others = session.one("select count(*) from pg_replication_slots where not temporary")?;
    ensure!(others == "0", "others follow this PostgreSQL by {others} slots, which the new one would not know of");
    // Somebody may follow it without a slot too, or be making a copy of it. The new server would begin another log than the one
    // that they have.
    ensure!(session.one(OTHERS)? == "0", "others follow this PostgreSQL already");
    // It would count the new server as one of those that it waits for.
    ensure!(
        session.one("show synchronous_standby_names")?.is_empty(),
        "this PostgreSQL waits for others before it confirms anything"
    );
    // The new one takes it that this one has stored all that it sent, and this one may not come to that any more.
    ensure!(
        session.one("show archive_mode")? == "off",
        "this PostgreSQL stores its log elsewhere, and a part could be missing there"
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

/// How many bytes there is room for where the database is.
fn room(data: &Path) -> Result<u64> {
    let path = CString::new(data.as_os_str().as_bytes())?;
    // SAFETY: plain numbers, for which noughts will do.
    let mut about: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a path that ends, and the answer lives across the call.
    ensure!(unsafe { libc::statvfs(path.as_ptr(), &raw mut about) } == 0, std::io::Error::last_os_error());
    Ok(about.f_bavail as u64 * about.f_frsize as u64)
}

impl Line {
    /// Looks now and then at how much of its log PostgreSQL keeps for the new one, and ends that before the disk is full of
    /// it. This has a session of its own, as whoever has the other one may be busy with a round of the copy for minutes.
    fn guard(&self, slot: &str, most: u64) {
        let (began, mut session) = (Instant::now(), None);
        while !self.over.load(Ordering::Acquire) {
            match self.too_much(slot, most, &mut session) {
                Ok(None) => {}
                Ok(Some(why)) => {
                    *self.ended.lock().unwrap() = Some(format!("after {} s {why}", began.elapsed().as_secs()));
                    return;
                }
                // If PostgreSQL has ended, so has the slot.
                Err(_) => session = None,
            }
            thread::sleep(SILENCE);
        }
    }

    /// Why no more of the log is to be kept, if it is too much, and then it is not any more.
    fn too_much(&self, slot: &str, most: u64, session: &mut Option<Session>) -> Result<Option<String>> {
        let session = match session {
            Some(session) => session,
            none => none.insert(self.cluster.session()?),
        };
        // PostgreSQL keeps all since its last checkpoint in any case, so only what is older is kept for the new one.
        let kept = "select greatest(pg_wal_lsn_diff(redo_lsn, restart_lsn), 0)::bigint \
                    from pg_replication_slots, pg_control_checkpoint()";
        let kept = session.one(&format!("{kept} where slot_name = '{slot}'"))?.parse::<u64>()?;
        let room = room(&self.cluster.data.join("pg_wal"))?;
        let why = if kept > most {
            format!("the new server is so far behind that {} MiB of the log had to be kept for it", kept >> 20)
        } else if room < most {
            format!("only {} MiB are free on the disk where PostgreSQL has its log", room >> 20)
        } else {
            return Ok(None);
        };
        // The slot goes with the session that made it.
        let end = "select count(pg_terminate_backend(active_pid)) from pg_replication_slots where slot_name";
        session.one(&format!("{end} = '{slot}'"))?;
        Ok(Some(why))
    }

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
        *self.way.lock().unwrap() = Some(stream.try_clone()?);
        *self.out.lock().unwrap() = Some(to);
        if self.over.load(Ordering::Acquire) {
            return Ok(());
        }
        // What the new PostgreSQL has called here, and in which call.
        let mut database: Option<(u32, UnixStream)> = None;
        let end = |of: Option<(u32, UnixStream)>| drop(of.map(|(_, before)| before.shutdown(Shutdown::Both)));
        let ended = loop {
            let message = match follow::read(&mut from) {
                Ok(message) => message,
                Err(why) => break Err(why.into()),
            };
            match message {
                Message::Call(number) => {
                    end(database.take());
                    match self.cluster.call().and_then(|stream| Ok((stream.try_clone()?, stream))) {
                        Ok((stream, answers)) => {
                            stream.set_write_timeout(Some(Duration::from_secs(10)))?;
                            database = Some((number, stream));
                            let line = Arc::clone(self);
                            thread::spawn(move || line.pass_on(number, answers));
                        }
                        // It tries again after a moment.
                        Err(_) => self.write(&Message::End(number))?,
                    }
                }
                Message::Bytes(number, bytes) => {
                    if let Some((_, to)) = database.as_mut().filter(|(own, _)| *own == number)
                        && to.write_all(&bytes).is_err()
                    {
                        // The other side is told so by who reads from it.
                        end(database.take());
                    }
                }
                Message::End(number) => end(database.take_if(|(own, _)| *own == number)),
                Message::Word(word) => {
                    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
                    let word = serde_json::from_slice(&word)?;
                    *self.heard.lock().unwrap() = Some((word, Instant::now()));
                }
            }
        };
        end(database);
        ended
    }

    /// Passes on what the database here says to the new one in this call.
    fn pass_on(&self, number: u32, mut from: UnixStream) {
        let mut bytes = vec![0; 256 << 10];
        while let Ok(some @ 1..) = from.read(&mut bytes) {
            if self.write(&Message::Bytes(number, bytes[..some].to_vec())).is_err() {
                // The line is gone, and with it the call that this belongs to.
                let _ = from.shutdown(Shutdown::Both);
                return;
            }
        }
        let _ = self.write(&Message::End(number));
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
        // First, as somebody may be writing to it, who would go on until then.
        if let Some(way) = self.way.lock().unwrap().take() {
            let _ = way.shutdown(Shutdown::Both);
        }
        *self.out.lock().unwrap() = None;
    }
}

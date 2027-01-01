//! What copies are fitted with and started from. It is made once for all rehearsals of a move and its landing, and they all
//! go the same way, so that a landing does nothing that was not tried before:
//!
//! 1. A helper machine fits a copy that is thrown away. What takes long is made there, and goes to a disk to start from.
//! 2. A machine starts from that disk with the server's own kernel, and waits.
//! 3. It gets a disk with the server's state, fits that in a moment, and goes on with the server's own start.
//!
//! Only the third has to happen while the old server is held. All of it is on a network with no way out, so that a copy
//! cannot act as the server towards anyone.

use std::collections::VecDeque;
use std::pin::Pin;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_stream::{Stream, StreamExt};
use touchdown_fitter::compare::{self, Finding};
use touchdown_fitter::facts::Facts;
use touchdown_fitter::said::Listener;
use touchdown_wire::follow::Place;
use touchdown_wire::mapper::Volume;
use touchdown_wire::tunnel::End;
use virtax::{
    Block, Bytes, Client, Conflict, DiskId, Egress, Ended, Exec, Exhausted, MachineId, Net, NetworkId, Size, Typed,
    WhenItEnds, Written,
};

use crate::site::{self, LANDING, NET, PART_OF};

const FITTER: &str = "/touchdown-fitter";
/// Where the fitter keeps the start-up images that it made, for the next copy of the same server.
const IMAGES: &str = "/touchdown/images";
/// The serial number by which a machine that waits knows the server's disk.
const ROOT: &str = "root";
/// And the one by which it knows that this server is to start before the landing, and to follow the old one's database.
const FOLLOWS: &str = "follow";
/// How long a copy may take to start and to say what it sees.
pub const PATIENCE: Duration = Duration::from_secs(300);
/// How long a disk may be held by the machine that had it before.
const LETS_GO: Duration = Duration::from_secs(60);
/// How long the memory of a machine that was removed may still count as taken, such as that of the rehearsal right before a
/// landing. Everybody is served while this is waited for.
const HAS_ROOM: Duration = Duration::from_secs(20);
/// What a copy writes when it will not start any more, so that nobody waits for it.
const STUCK: [&str; 5] = [
    "Kernel panic - not syncing",
    "(initramfs)",
    "Dropping to a shell!",
    "Touchdown: there is no disk here",
    "You are in rescue mode",
];

/// The old server's disk, as the agent found it.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Found {
    /// What the old server calls it.
    pub disk: String,
    pub volumes: Vec<Volume>,
}

/// What to do with the copies, beyond what is done with every one.
#[derive(Clone, Debug, Default)]
pub struct Wishes {
    pub fixes: Vec<String>,
    pub checks: Vec<String>,
    pub cpus: Option<u32>,
    pub memory: Option<u64>,
    /// The new server's end of a tunnel from the old one, but for what only a look at that one tells.
    pub tunnel: Option<End>,
    /// Where the new server can hear the old one's database.
    pub follow: Option<Place>,
    /// What may run on the new server before the landing, while its database can only be read.
    pub early: Vec<String>,
}

/// Completes one end of the tunnel by where people come in at the old server.
pub fn at_the_old(mut end: End, old: &Facts) -> Result<End> {
    let card = old.card.as_ref().context("the old server has no network card with a way out")?;
    end.card.clone_from(&card.name);
    end.addresses = card.addresses.iter().map(|address| address.parse()).collect::<Result<_, _>>()?;
    ensure!(!end.addresses.is_empty(), "the old server has no address of IPv4 that people could still come to");
    Ok(end)
}

/// A disk to start from, made for one state of a server.
#[derive(Clone)]
pub struct Prepared {
    pub start: DiskId,
    /// The server that it was made for.
    pub old: Facts,
    pub changes: Vec<String>,
}

pub struct Hangar {
    client: Client,
    name: String,
    helper: MachineId,
    /// The disk that those to start from are copies of.
    boot: DiskId,
    network: NetworkId,
    /// Turns true when all has to end.
    stop: watch::Receiver<bool>,
}

impl Hangar {
    /// `number` keeps its names apart from those of one that was not finished, which go with the move.
    pub async fn open(
        client: &Client,
        name: &str,
        number: usize,
        image: &str,
        (fitter, boot): (Vec<u8>, Vec<u8>),
        network: Option<NetworkId>,
        stop: watch::Receiver<bool>,
    ) -> Result<Self> {
        // The new server stays on this one.
        let network = match network {
            Some(there) => there,
            None => client.networks().create().name(name).label(PART_OF, name).await?.id,
        };
        let disks = client.disks();
        let named = |what: &str| format!("{name}-{what}-{number}");
        let system = site::from_image(client, name, image, named("fitter"));
        let start = disks.create(Bytes::mib(512)).name(named("start")).label(PART_OF, name).wait();
        let images = disks.create(Bytes::gib(4)).name(named("images")).label(PART_OF, name).wait();
        // All to their end, as what is still being made cannot be found and removed.
        let (system, start, images) = tokio::join!(system, start, images);
        let (system, start, images) = (system?, start?, images?);
        let helper = client
            .machines()
            .create_oci(&system, Size::new(2, Bytes::mib(1024)))
            .name(named("fitter"))
            .label(PART_OF, name)
            .command(["/bin/sh", "-c", "while :; do sleep 3600; done"])
            .when_it_ends(WhenItEnds::RestartOnFailure)
            .block(Block::new("boot-to-be", &start.id))
            .block(Block::new("images", &images.id).mount_at(IMAGES))
            // It runs programs of the copies.
            .net(Net::new(NET, &network).egress(Egress::Nothing))
            .wait()
            .await?;
        let helper = site::arrived(helper, "the fitter's machine")?;
        let size = Bytes::new(fitter.len() as u64);
        let files = client.machine(&helper).fs();
        files.write(FITTER, tokio_stream::once(fitter), Some(0o755), Some(size)).await.context("sending the fitter")?;
        let hangar = Self { client: client.clone(), name: name.into(), helper, boot: start.id, network, stop };
        hangar.run(&["write", "boot-to-be"], boot).await.context("writing the boot disk")?;
        client.machine(&hangar.helper).unplug("boot-to-be").await.context("taking the boot disk away")?;
        Ok(hangar)
    }

    /// Runs the fitter in the helper machine, and answers what it says. Told to stop it does not wait for the end, as the
    /// machine goes then.
    async fn run(&self, words: &[&str], input: Vec<u8>) -> Result<Value> {
        let mut stop = self.stop.clone();
        tokio::select! {
            said = self.run_on(words, input) => said,
            _ = stop.wait_for(|stop| *stop) => bail!("told to stop"),
        }
    }

    async fn run_on(&self, words: &[&str], input: Vec<u8>) -> Result<Value> {
        let command = Exec::new([&[FITTER], words].concat().iter().copied()).timeout(Duration::from_secs(600));
        let typed: Vec<Typed> =
            input.chunks(64 << 10).map(|part| Typed::Chunk(part.into())).chain([Typed::End]).collect();
        // The input goes on past what was typed, as the command would be ended with it otherwise.
        let typed = tokio_stream::iter(typed).chain(tokio_stream::pending());
        let mut written = self.client.machine(&self.helper).exec(command, typed).await?;
        let (mut said, mut errors, mut ended) = (Vec::new(), Vec::new(), None);
        while let Some(part) = written.next().await {
            match part? {
                Written::Output(bytes) => said.extend(bytes),
                Written::Errors(bytes) => errors.extend(bytes),
                Written::Exited(how) => ended = Some(how),
                _ => {}
            }
        }
        let errors = String::from_utf8_lossy(&errors);
        let said: Value = serde_json::from_slice(&said)
            .with_context(|| format!("the fitter ended early ({ended:?}): {}", errors.trim()))?;
        if said["event"] == "failed" || ended != Some(Ended::Code(0)) {
            bail!("{}", said["why"].as_str().unwrap_or("the fitter failed"));
        }
        Ok(said)
    }

    /// A copy of a disk that goes with the move.
    async fn copy(&self, disk: &DiskId, name: &str) -> Result<DiskId> {
        let copy = let_go(|| self.client.disk(disk).copy().name(name).label(PART_OF, &self.name).wait());
        Ok(copy.await.with_context(|| format!("copying a disk for {name}"))?.id)
    }

    /// Makes a disk that a machine can start from and wait for the server's disk, by the example of the copy on `disk`,
    /// which stays as it is. `from` is that disk as it is on the old server.
    pub async fn prepare(&self, disk: &DiskId, old: Facts, from: &Found, wishes: &Wishes) -> Result<Prepared> {
        let order = json!({
            "facts": old, "disk": from.disk, "volumes": from.volumes,
            "report": true, "checks": wishes.checks, "fixes": wishes.fixes,
            "tunnel": wishes.tunnel.clone().map(|end| at_the_old(end, &old)).transpose()?, "follow": wishes.follow, "early": wishes.early,
        });
        let start = self.copy(&self.boot, &format!("{}-start", self.name)).await?;
        let example = self.copy(disk, &format!("{}-example", self.name)).await?;
        let helper = self.client.machine(&self.helper);
        let prepared = async {
            helper.plug(Block::new("start", &start)).await.context("giving the fitter a disk to start from")?;
            helper.plug(Block::new("copy", &example)).await.context("giving the copy to the fitter")?;
            self.run(&["prepare", "copy", "start"], serde_json::to_vec(&order)?).await.context("fitting the copy")
        };
        let prepared = prepared.await;
        // Also when it failed, as the next ones come under the same names. One that was not plugged in is no loss.
        let gone = [helper.unplug("copy").await, helper.unplug("start").await];
        let removed = self.throw_away(&example).await;
        let changes = match prepared {
            Ok(mut prepared) => serde_json::from_value(prepared["changes"].take())?,
            Err(why) => {
                let _ = self.throw_away(&start).await;
                return Err(why);
            }
        };
        for gone in gone {
            gone.context("taking a disk from the fitter")?;
        }
        removed.context("removing the fitter's copy")?;
        Ok(Prepared { start, old, changes })
    }

    /// Removes a disk that nothing needs any more.
    pub async fn throw_away(&self, disk: &DiskId) -> Result<()> {
        let_go(|| async { self.client.disk(disk).remove().await }).await?;
        Ok(())
    }

    /// Starts a machine that waits for a disk of the server that `prepared` was made for. With `landing` it may become the
    /// server.
    pub async fn take_off(&self, name: &str, prepared: &Prepared, wishes: &Wishes, landing: bool) -> Result<Waiting> {
        ensure!(!*self.stop.borrow(), "told to stop");
        let old = &prepared.old;
        let start = self.copy(&prepared.start, &format!("{name}-start")).await?;
        // Room for what the kernel keeps for itself, and does not count.
        let memory = wishes.memory.unwrap_or_else(|| (old.memory >> 20).next_multiple_of(256).max(512));
        let cpus = wishes.cpus.unwrap_or_else(|| old.cpus.max(1));
        let made = let_go(|| {
            let machine = self.client.machines().create_efi(&start, Size::new(cpus, Bytes::mib(memory)));
            let machine = machine.name(name).label(PART_OF, &self.name);
            let machine = if landing { machine.label(LANDING, &self.name) } else { machine };
            machine.net(Net::new(NET, &self.network).egress(Egress::Nothing)).wait()
        })
        .await;
        let machine = match made {
            Ok(machine) => machine,
            Err(why) => {
                let _ = self.client.disk(&start).remove().await;
                return Err(why).context("Virtax refused the copy's machine");
            }
        };
        let id = machine.machine().id.clone();
        let mut waiting = Waiting {
            client: self.client.clone(),
            id: id.clone(),
            disks: vec![start],
            ear: Ear::new(&self.client, &id, self.stop.clone()),
        };
        let until = tokio::time::Instant::now() + PATIENCE;
        let ready = match site::arrived(machine, "the copy's machine") {
            Ok(_) => waiting.ear.wait_for(&["waiting"], until).await,
            Err(why) => Err(why),
        };
        match ready {
            Ok(_) => Ok(waiting),
            Err(why) => {
                waiting.remove().await?;
                Err(why).context("the server's kernel did not get as far as to wait for its disk")
            }
        }
    }

    /// Those of these ports of a copy that answer another machine on its network, as they will those from outside.
    pub async fn answering(&self, address: &str, ports: &[u16]) -> Result<Vec<u16>> {
        if ports.is_empty() {
            return Ok(vec![]);
        }
        let ports: Vec<String> = ports.iter().map(u16::to_string).collect();
        let words: Vec<&str> = ["reach", address].into_iter().chain(ports.iter().map(String::as_str)).collect();
        let answer = self.run(&words, vec![]).await.context("trying the copy's ports")?;
        Ok(serde_json::from_value(answer["ports"].clone())?)
    }
}

/// A machine that waits for the server's disk, or has it.
pub struct Waiting {
    client: Client,
    pub id: MachineId,
    /// Its own, to go with it.
    disks: Vec<DiskId>,
    pub ear: Ear,
}

/// Asks again while the machine that had a disk has not let go of it, which is a moment after it was unplugged, or while
/// there is no room for one more.
pub async fn let_go<T, F: IntoFuture<Output = Result<T, virtax::Error>>>(
    ask: impl Fn() -> F,
) -> Result<T, virtax::Error> {
    let asked = Instant::now();
    loop {
        match ask().await {
            Err(virtax::Error::Conflict(Conflict::DiskNotLetGo { .. })) if asked.elapsed() < LETS_GO => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(virtax::Error::Exhausted(Exhausted::NoRoom { .. })) if asked.elapsed() < HAS_ROOM => {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            answer => return answer,
        }
    }
}

impl Waiting {
    /// Gives it the disk, which is its own from now on.
    pub async fn give(&mut self, disk: DiskId) -> Result<()> {
        self.give_as(ROOT, disk).await
    }

    /// The same, for the server on it to start only as far as its database, and to have that follow the old one's.
    pub async fn give_to_follow(&mut self, disk: DiskId) -> Result<()> {
        self.give_as(FOLLOWS, disk).await
    }

    async fn give_as(&mut self, serial: &str, disk: DiskId) -> Result<()> {
        self.disks.push(disk.clone());
        self.client.machine(&self.id).plug(Block::new(serial, &disk)).await.context("giving the machine its disk")?;
        Ok(())
    }

    pub async fn remove(self) -> Result<()> {
        site::remove(&self.client, &self.id, &self.disks).await
    }
}

type Port = Pin<Box<dyn Stream<Item = Result<Vec<u8>, virtax::Error>> + Send>>;

/// Hardly any start takes this long.
const LATE: Duration = Duration::from_secs(12);

/// Hears what a machine says on its serial port.
pub struct Ear {
    client: Client,
    machine: MachineId,
    stop: watch::Receiver<bool>,
    port: Option<Port>,
    listener: Listener,
    heard: VecDeque<Value>,
    /// What it said of why its start takes long.
    late: Vec<Value>,
    /// When it is given up, as it wrote that it will not start.
    stuck: Option<tokio::time::Instant>,
}

impl Ear {
    fn new(client: &Client, machine: &MachineId, stop: watch::Receiver<bool>) -> Self {
        Self {
            client: client.clone(),
            machine: machine.clone(),
            stop,
            port: None,
            listener: Listener::default(),
            heard: VecDeque::new(),
            late: Vec::new(),
            stuck: None,
        }
    }

    /// Waits for one of these events. Fails when the machine says that it failed or writes that it is stuck, and when it
    /// says nothing until then.
    pub async fn wait_for(&mut self, events: &[&str], until: tokio::time::Instant) -> Result<Value> {
        loop {
            while let Some(event) = self.heard.pop_front() {
                if events.iter().any(|name| event["event"] == *name) {
                    return Ok(event);
                }
                if event["event"] == "failed" {
                    bail!("{}", event["why"].as_str().unwrap_or("the copy failed"));
                }
                if event["event"] == "late" {
                    self.late.push(event);
                }
            }
            let mut stop = self.stop.clone();
            tokio::select! {
                heard = self.listen(until) => heard?,
                _ = stop.wait_for(|stop| *stop) => bail!("told to stop"),
            }
        }
    }

    /// What is known of why a start that took this long did, if that was long. `said` is how it said that it is up.
    pub fn held_up(&self, took: Duration, said: &Value) -> Value {
        if took < LATE {
            return Value::Null;
        }
        // Lines of the kernel and of systemd. What others write there may be nobody's business.
        let wrote = self.listener.others(100).iter().map(|line| line.trim()).filter(|line| line.starts_with('['));
        let wrote: Vec<&str> = wrote.collect();
        json!({"by_its_clock": said["seconds"], "waited_for": self.late, "wrote": wrote[wrote.len().saturating_sub(20)..]})
    }

    /// Hears a little more.
    async fn listen(&mut self, until: tokio::time::Instant) -> Result<()> {
        // One that starts again and again is not silent, and is given up all the same.
        let until = self.stuck.unwrap_or(until).min(until);
        let port = match &mut self.port {
            Some(port) => port,
            None => match self.client.machine(&self.machine).console(tokio_stream::pending()).await {
                Ok(port) => self.port.insert(port),
                Err(why) if tokio::time::Instant::now() >= until => return Err(self.last_words(&format!("{why}"))),
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    return Ok(());
                }
            },
        };
        match tokio::time::timeout_at(until, port.next()).await {
            Err(_) => return Err(self.last_words("")),
            Ok(Some(bytes)) => {
                for said in self.listener.hear(&bytes.context("the copy's serial port")?) {
                    self.heard.push_back(serde_json::from_slice(&said)?);
                }
            }
            // The machine is off, or was started again.
            Ok(None) => {
                self.port = None;
                tokio::time::sleep(Duration::from_millis(200)).await;
                if tokio::time::Instant::now() >= until {
                    return Err(self.last_words(""));
                }
            }
        }
        let wrote = |sign: &&str| self.listener.others(20).iter().any(|line| line.contains(*sign));
        if self.stuck.is_none() && STUCK.iter().any(wrote) {
            // For the rest of what it says about it.
            self.stuck = Some(tokio::time::Instant::now() + Duration::from_secs(2));
        }
        Ok(())
    }

    fn last_words(&self, why: &str) -> anyhow::Error {
        let last = self.listener.others(4).join(" | ");
        let last = if last.is_empty() { "it wrote nothing on its serial port".to_owned() } else { last };
        let why = if why.is_empty() { String::new() } else { format!(" ({why})") };
        anyhow::Error::new(Stuck(format!("it does not start{why}. The last lines on its serial port: {last}")))
    }
}

/// A copy that does not start, which is a finding and not a failure of the rehearsal.
#[derive(Debug)]
pub struct Stuck(pub String);

impl std::fmt::Display for Stuck {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        to.write_str(&self.0)
    }
}

impl std::error::Error for Stuck {}

/// What a copy lacks, once it has started as far as it will, and which of its ports answered.
pub async fn judged(hangar: &Hangar, old: &Facts, new: &Facts) -> Result<(Vec<Finding>, Vec<u16>)> {
    let mut found = compare::compare(old, new);
    let mut answered = vec![];
    if let Some(address) = new.card.as_ref().and_then(|card| card.addresses.first()) {
        answered = hangar.answering(address, &compare::outward(old, new)).await?;
        found.extend(compare::unreached(old, new, &answered));
    }
    found.sort_by_key(|finding| !finding.bad);
    Ok((found, answered))
}

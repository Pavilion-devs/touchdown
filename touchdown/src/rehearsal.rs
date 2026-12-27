//! Lands on a throwaway copy, to find out what would go wrong.
//!
//! The copy is fitted in a helper machine, started on a network with no way out, so that it cannot act as the server
//! towards anyone, and asked what it sees. What it lacks of the old server is told in a line each.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio_stream::StreamExt;
use touchdown_fitter::compare::{self, Finding};
use touchdown_fitter::facts::Facts;
use touchdown_fitter::said::Listener;
use virtax::{
    Block, Bytes, Client, Conflict, DiskId, Egress, Ended, Exec, MachineId, Net, NetworkId, RemoveDisks, Size, Typed,
    WhenItEnds, Written,
};

use crate::site::{self, PART_OF};

const FITTER: &str = "/touchdown-fitter";
/// How long a copy may take to start and to say what it sees.
const PATIENCE: Duration = Duration::from_secs(300);
/// How long a disk may be held by the machine that had it before.
const LETS_GO: Duration = Duration::from_secs(60);
/// What a copy writes when it will not start any more, so that nobody waits for it.
const STUCK: [&str; 5] = [
    "Kernel panic - not syncing",
    "(initramfs)",
    "Dropping to a shell!",
    "Touchdown: there is no disk here",
    "You are in rescue mode",
];

/// What the copies are fitted with and started from. It is made once for all rehearsals of a move.
pub struct Hangar {
    client: Client,
    name: String,
    helper: MachineId,
    /// The disk that every copy starts from.
    boot: DiskId,
    network: NetworkId,
    /// Turns true when all has to end.
    stop: watch::Receiver<bool>,
}

/// What to do with the copies, beyond what is done with every one.
#[derive(Clone, Debug, Default)]
pub struct Wishes {
    pub fixes: Vec<String>,
    pub checks: Vec<String>,
    pub cpus: Option<u32>,
    pub memory: Option<u64>,
}

pub struct Rehearsed {
    pub found: Vec<Finding>,
    pub changes: Vec<String>,
    pub fitting: Duration,
    /// From asking for the machine until the copy had said what it sees.
    pub flight: Duration,
}

impl Hangar {
    /// `number` keeps its names apart from those of one that was not finished, which go with the move.
    pub async fn open(
        client: &Client,
        name: &str,
        number: usize,
        image: &str,
        fitter: Vec<u8>,
        boot: Vec<u8>,
        stop: watch::Receiver<bool>,
    ) -> Result<Self> {
        let network =
            client.networks().create().name(format!("{name}-rehearsals-{number}")).label(PART_OF, name).await?;
        let system =
            client.disks().from_image(image).name(format!("{name}-fitter-{number}")).label(PART_OF, name).wait();
        let start =
            client.disks().create(Bytes::mib(48)).name(format!("{name}-start-{number}")).label(PART_OF, name).wait();
        // Both to their end, as what is still being made cannot be found and removed.
        let (system, start) = tokio::join!(system, start);
        let (system, start) = (system?, start?);
        let helper = client
            .machines()
            .create_oci(&system.id, Size::new(2, Bytes::mib(1024)))
            .name(format!("{name}-fitter-{number}"))
            .label(PART_OF, name)
            .command(["/bin/sh", "-c", "while :; do sleep 3600; done"])
            .when_it_ends(WhenItEnds::RestartOnFailure)
            .block(Block::new("start", &start.id))
            // It runs programs of the copies.
            .net(Net::new("main", &network.id).egress(Egress::Nothing))
            .wait()
            .await?;
        let helper = site::arrived(helper, "the fitter's machine")?;
        let size = Bytes::new(fitter.len() as u64);
        let files = client.machine(&helper).fs();
        files.write(FITTER, tokio_stream::once(fitter), Some(0o755), Some(size)).await.context("sending the fitter")?;
        let hangar =
            Self { client: client.clone(), name: name.into(), helper, boot: start.id, network: network.id, stop };
        hangar.run(&["write", "start"], boot).await.context("writing the boot disk")?;
        client.machine(&hangar.helper).unplug("start").await.context("taking the boot disk away")?;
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

    /// Changes the copy on `disk` so that it runs here, and answers what was changed.
    pub async fn fit(&self, disk: &DiskId, facts: &Facts, from: &str, wishes: &Wishes) -> Result<Vec<String>> {
        let order = json!({
            "facts": facts, "disk": from, "report": true, "checks": wishes.checks, "fixes": wishes.fixes,
        });
        let helper = self.client.machine(&self.helper);
        helper.plug(Block::new("copy", disk)).await.context("giving the copy to the fitter")?;
        let fitted = self.run(&["fit", "copy"], serde_json::to_vec(&order)?).await;
        // Also when it failed, as the next copy comes under the same name.
        helper.unplug("copy").await.context("taking the copy from the fitter")?;
        let changes = fitted.context("fitting the copy")?["changes"].take();
        Ok(serde_json::from_value(changes)?)
    }

    /// Fits the copy on `disk`, starts it, and answers what it lacks. Leaves nothing behind, whatever happens.
    pub async fn rehearse(
        &self,
        number: usize,
        disk: DiskId,
        old: &Facts,
        from: &str,
        wishes: &Wishes,
    ) -> Result<Rehearsed> {
        let mut disks = vec![disk.clone()];
        let name = format!("{}-rehearsal-{number}", self.name);
        let ended = self.fly(&name, &mut disks, old, from, wishes).await;
        // Those that a machine had went with it, so that there may be none.
        for disk in disks {
            let _ = self.client.disk(&disk).remove().await;
        }
        ended
    }

    async fn fly(
        &self,
        name: &str,
        disks: &mut Vec<DiskId>,
        old: &Facts,
        from: &str,
        wishes: &Wishes,
    ) -> Result<Rehearsed> {
        let mut stop = self.stop.clone();
        let disk = disks[0].clone();
        let began = Instant::now();
        let changes = self.fit(&disk, old, from, wishes).await?;
        let fitting = began.elapsed();
        ensure!(!*stop.borrow(), "told to stop");

        let began = Instant::now();
        let boot = self.client.disk(&self.boot).copy().name(format!("{name}-start")).label(PART_OF, &self.name);
        let boot = boot.wait().await.context("copying the boot disk")?;
        disks.push(boot.id.clone());
        // Room for what the kernel keeps for itself, and does not count.
        let memory = wishes.memory.unwrap_or_else(|| (old.memory >> 20).next_multiple_of(256).max(512));
        let cpus = wishes.cpus.unwrap_or_else(|| old.cpus.max(1));
        let asked = Instant::now();
        let machine = loop {
            let machine = self
                .client
                .machines()
                .create_efi(&boot.id, Size::new(cpus, Bytes::mib(memory)))
                .name(name)
                .label(PART_OF, &self.name)
                .block(Block::new("root", &disk))
                .net(Net::new("main", &self.network).egress(Egress::Nothing))
                .wait()
                .await;
            match machine {
                // The helper's worker lets the disk go a moment after it was unplugged.
                Err(virtax::Error::Conflict(Conflict::DiskNotLetGo { .. })) if asked.elapsed() < LETS_GO => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                machine => break machine.context("Virtax refused the copy's machine")?,
            }
        };
        let id = machine.machine().id.clone();
        let heard = match site::arrived(machine, "the copy's machine") {
            Ok(_) => tokio::select! {
                heard = self.listen(&id) => heard,
                _ = stop.wait_for(|stop| *stop) => Err(anyhow::anyhow!("told to stop")),
            },
            Err(why) => Err(why),
        };
        let flight = began.elapsed();
        let found = match heard {
            Ok(Heard::Facts(new)) => self.reached(old, &new).await.map(|unreached| {
                let mut found = compare::compare(old, &new);
                found.extend(unreached);
                found.sort_by_key(|finding| !finding.bad);
                found
            }),
            Ok(Heard::Stuck(last)) => {
                let what =
                    if last.is_empty() { "it wrote nothing on its serial port".into() } else { last.join(" | ") };
                Ok(vec![Finding {
                    bad: true,
                    what: format!("it does not start. The last lines on its serial port: {what}"),
                }])
            }
            Err(why) => Err(why),
        };
        let handle = self.client.machine(&id);
        let _ = handle.stop().force().wait().await;
        // Its disks are both made for this.
        handle.remove().disks(RemoveDisks::All).await.context("removing the copy's machine")?;
        Ok(Rehearsed { found: found?, changes, fitting, flight })
    }

    /// Waits until the copy says on its serial port what it sees, or that it will not start.
    async fn listen(&self, machine: &MachineId) -> Result<Heard> {
        let mut listener = Listener::default();
        let last = |listener: &Listener| Heard::Stuck(listener.others(4).to_vec());
        let until = tokio::time::Instant::now() + PATIENCE;
        let mut port = self.client.machine(machine).console(tokio_stream::pending()).await?;
        let mut told_stuck = None;
        loop {
            let until = told_stuck.unwrap_or(until);
            // One that starts again and again is not silent, and is given up all the same.
            if tokio::time::Instant::now() >= until {
                return Ok(last(&listener));
            }
            let bytes = match tokio::time::timeout_at(until, port.next()).await {
                Err(_) => return Ok(last(&listener)),
                Ok(Some(bytes)) => bytes.context("the copy's serial port")?,
                // The machine is off, or was started again.
                Ok(None) => {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    match self.client.machine(machine).console(tokio_stream::pending()).await {
                        Ok(again) => port = again,
                        Err(_) => return Ok(last(&listener)),
                    }
                    continue;
                }
            };
            if let Some(said) = listener.hear(&bytes) {
                return Ok(Heard::Facts(Box::new(serde_json::from_slice(&said)?)));
            }
            if told_stuck.is_none()
                && listener.others(20).iter().any(|line| STUCK.iter().any(|sign| line.contains(sign)))
            {
                // For the rest of what it says about it.
                told_stuck = Some(tokio::time::Instant::now() + Duration::from_secs(2));
            }
        }
    }

    /// Tries the copy's ports from another machine on its network, as those who come from outside will.
    async fn reached(&self, old: &Facts, new: &Facts) -> Result<Vec<Finding>> {
        let Some(address) = new.card.as_ref().and_then(|card| card.addresses.first()) else {
            return Ok(vec![]);
        };
        let ports: Vec<String> = compare::outward(old, new).iter().map(u16::to_string).collect();
        if ports.is_empty() {
            return Ok(vec![]);
        }
        let words: Vec<&str> = ["reach", address].into_iter().chain(ports.iter().map(String::as_str)).collect();
        let answer = self.run(&words, vec![]).await.context("trying the copy's ports")?;
        let answer: Vec<u16> = serde_json::from_value(answer["ports"].clone())?;
        Ok(compare::unreached(old, new, &answer))
    }
}

enum Heard {
    Facts(Box<Facts>),
    /// With the last lines that it wrote.
    Stuck(Vec<String>),
}

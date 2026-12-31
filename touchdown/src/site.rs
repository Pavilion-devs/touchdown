//! What a move has on Virtax: a network of its own, the receiver's machine, the disk it writes, and a public port that
//! leads to it. And the public ports that are to lead to the new server.
//!
//! All of it carries the move's name as a label. So nothing has to be remembered to clean up after a move, not even
//! after one whose `touchdown` was killed. For the same reason the labels also say how far a landing got: `LANDING` is on
//! a machine that may become the server, and `SERVER` on one that is.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use touchdown_wire::follow::{self, Place};
use touchdown_wire::{seal, tunnel};
use virtax::{
    Arrival, Block, Bytes, Client, Disk, DiskId, DiskState, Egress, Machine, MachineId, Net, Network, NetworkId, Phase,
    PortProtocol, Ports, PublicPort, RangeUse, Size, Target, WhenItEnds,
};

/// On what a move needs until it is over.
pub const PART_OF: &str = "touchdown";
/// On the disks it leaves behind.
const COPY_OF: &str = "touchdown-copy";
/// On a machine that waits for the last state of the old server, or has it, until it is known how the landing ended.
pub const LANDING: &str = "touchdown-landing";
/// On the new server and all that belongs to it.
pub const SERVER: &str = "touchdown-server";
/// On a public port, with the port of the server that it is for.
const LEADS_TO: &str = "touchdown-port";
/// The net's name in the new server's machine, as in all others.
pub const NET: &str = "main";
/// The disk's name in the receiver's machine.
pub const REPLICA: &str = "replica";
const PORT: u16 = 9000;
/// The receiver is sent into the running machine, so it does not have to be in an image or in a registry.
const RECEIVER: &str = "/touchdown-receiver";
const KEY: &str = "/touchdown-key";
/// An image with a shell in registries other than Docker's. Any of them may refuse as well, after many downloads from one address.
const ELSEWHERE: [&str; 2] = ["mirror.gcr.io/library/busybox:1.37", "public.ecr.aws/docker/library/busybox:1.37"];

pub struct Plan {
    pub name: String,
    /// How large the server's disk is.
    pub size: u64,
    /// Which of the cluster's ranges the public port comes from, or any that has ports.
    pub range: Option<String>,
    /// Where the server reaches the cluster, if not at the address the cluster knows, as behind a cloud's NAT.
    pub at: Option<String>,
    /// Who may reach the receiver.
    pub from: Vec<String>,
    /// Any image with a shell.
    pub image: String,
    /// The key of the move, as a line, by which the agent and the receiver know each other.
    pub key: String,
    /// What the new server is to be reached at.
    pub open: Vec<Opening>,
    /// Whether the old server is to pass on who still comes there, for which the new one has a port of its own.
    pub way_on: bool,
    /// Whether the new server's database is to follow the old one's before the landing.
    pub follow: bool,
}

/// A port of the server that everyone may reach once it has landed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Opening {
    pub port: u16,
    pub udp: bool,
    /// The public port, or any.
    pub public: Option<u16>,
}

impl Opening {
    /// Reads `PORT`, `PORT/udp`, `PORT=PUBLIC` or `PORT/udp=PUBLIC`.
    pub fn read(text: &str) -> Result<Self> {
        let (inside, public) = text.split_once('=').map_or((text, None), |(inside, public)| (inside, Some(public)));
        let (port, udp) = match inside.split_once('/') {
            None | Some((_, "tcp")) => (inside.trim_end_matches("/tcp"), false),
            Some((port, "udp")) => (port, true),
            Some((_, other)) => bail!("{other} is neither tcp nor udp"),
        };
        let number = |text: &str| text.parse().with_context(|| format!("{text} is not a port"));
        Ok(Self { port: number(port)?, udp, public: public.map(number).transpose()? })
    }
}

pub struct Site {
    client: Client,
    name: String,
    replica: DiskId,
    machine: MachineId,
    /// Where the server finds the receiver.
    pub receiver: String,
    /// Where the new server will be found.
    pub open: Vec<Value>,
    /// Where the old server will find it, to pass people on.
    pub tunnel: Option<String>,
    /// The network of the new server, and where it hears the old one's database there, if it is to follow that.
    pub follow: Option<(NetworkId, Place)>,
}

impl Site {
    /// Makes it all, or leaves nothing behind.
    pub async fn open(client: &Client, plan: &Plan, receiver: Vec<u8>) -> Result<Self> {
        ensure!(
            Things::of(client, &plan.name).await?.count() == 0,
            "a move called {0} is on this cluster already: `touchdown abort {0}` removes it",
            plan.name
        );
        ensure!(
            server(client, SERVER, &plan.name).await?.is_none(),
            "a server called {} landed on this cluster before, so this move needs another name",
            plan.name
        );
        match Self::make(client, plan, receiver).await {
            Ok(site) => Ok(site),
            Err(why) => {
                clear(client, &plan.name).await.context("cleaning up")?;
                Err(why)
            }
        }
    }

    async fn make(client: &Client, plan: &Plan, receiver: Vec<u8>) -> Result<Self> {
        let name = &plan.name;
        let range = range(client, plan.range.as_deref()).await?;

        // The new server cannot call the receiver but on a network that both are on.
        let on = if plan.follow { name.clone() } else { format!("{name}-move") };
        let network = client.networks().create().name(on).label(PART_OF, name).await?;
        let boot = from_image(client, name, &plan.image, format!("{name}-receiver"));
        let replica = client
            .disks()
            .create(Bytes::mib(plan.size.div_ceil(1 << 20)))
            .name(format!("{name}-{REPLICA}"))
            .label(PART_OF, name)
            .wait();
        // Both to their end, as what is still being made cannot be found and removed.
        let (boot, replica) = tokio::join!(boot, replica);
        let (boot, replica) = (boot?, replica?);

        let inside = if plan.follow { format!("0.0.0.0:{}", follow::PORT) } else { String::new() };
        let wait_for_it =
            format!("until [ -x {RECEIVER} ]; do sleep 0.1; done; exec {RECEIVER} 0.0.0.0:{PORT} {inside} < {KEY}");
        let machine = client
            .machines()
            // It keeps 17 bytes for each chunk of 64 KiB.
            .create_oci(&boot, Size::new(2, Bytes::mib(384 + (plan.size >> 31))))
            .name(format!("{name}-receiver"))
            .label(PART_OF, name)
            .command(["/bin/sh", "-c", &wait_for_it])
            .when_it_ends(WhenItEnds::RestartOnFailure)
            .block(Block::new(REPLICA, &replica.id))
            // It holds all of the server's data, and has nobody to tell.
            .net(Net::new(NET, &network.id).egress(Egress::Nothing))
            .wait()
            .await?;
        let machine = arrived(machine, "the receiver's machine")?;
        // The receiver last, as the machine waits for that.
        for (path, bytes, mode) in [(KEY, plan.key.clone().into_bytes(), 0o600), (RECEIVER, receiver, 0o755)] {
            let size = Bytes::new(bytes.len() as u64);
            let files = client.machine(&machine).fs();
            let sent = files.write(path, tokio_stream::once(bytes), Some(mode), Some(size)).await;
            sent.with_context(|| format!("sending {path} into the receiver's machine"))?;
        }

        let follow = if plan.follow {
            let there = client.machine(&machine).get().await?;
            let at = there.shape.nets().next().and_then(|net| net.address.as_deref()?.split('/').next()?.parse().ok());
            let at: IpAddr = at.context("the receiver's machine has no address")?;
            let word = follow::word(&seal::key(&plan.key)?);
            Some((network.id, Place { at: SocketAddr::new(at, follow::PORT), word }))
        } else {
            None
        };
        let port = client
            .ports()
            .allocate(range.as_str(), PortProtocol::Tcp)
            .to(Target::new(&machine, NET, PORT))
            .from(plan.from.iter().cloned())
            .name(format!("{name}-receiver"))
            .label(PART_OF, name)
            .await?;
        // Now, so that people can be told where to go. What arrives there is dropped until the server has landed.
        let mut open = Vec::new();
        let for_the_old = Opening { port: tunnel::PORT, udp: true, public: None };
        for opening in plan.open.iter().chain(plan.way_on.then_some(&for_the_old)) {
            let protocol = if opening.udp { PortProtocol::Udp } else { PortProtocol::Tcp };
            let mut asked = client.ports().allocate(range.as_str(), protocol);
            if let Some(public) = opening.public {
                asked = asked.port(Ports::One(public));
            }
            let asked = asked.name(name).label(PART_OF, name).label(LEADS_TO, opening.port.to_string());
            let port = asked.await.with_context(|| format!("a public port for the server's port {}", opening.port))?;
            open.push(port);
        }
        let at = |port: &PublicPort| format!("{}:{}", plan.at.as_ref().unwrap_or(&port.address), port.port);
        let tunnel = plan.way_on.then(|| open.pop()).flatten().map(|port| at(&port));
        Ok(Self {
            client: client.clone(),
            name: name.clone(),
            replica: replica.id,
            machine,
            receiver: at(&port),
            open: open.iter().map(opened).collect(),
            tunnel,
            follow,
        })
    }

    /// A disk with what the receiver's has at this moment. The receiver has to be told to write nothing until this
    /// answers. One that is not `kept` goes when the move is over, unless a server has it.
    pub async fn copy(&self, name: &str, kept: bool) -> Result<DiskId> {
        let label = if kept { COPY_OF } else { PART_OF };
        let copy = self.client.disk(&self.replica).copy().name(name).label(label, &self.name).wait().await?;
        Ok(copy.id)
    }

    /// The last lines that the receiver wrote.
    pub async fn receiver_said(&self) -> Result<String> {
        use tokio_stream::StreamExt;
        let mut said = String::new();
        let mut lines = self.client.machine(&self.machine).logs(false, Some(20)).await?;
        while let Ok(Some(Ok(line))) = tokio::time::timeout(Duration::from_secs(5), lines.next()).await {
            said.push_str(&line.line);
            said.push('\n');
        }
        Ok(said)
    }
}

/// The name of the cluster's range that public ports come from: this one, or any that has ports.
pub async fn range(client: &Client, wanted: Option<&str>) -> Result<String> {
    let ranges = client.ranges().list().await?;
    let mut names = ranges.iter().filter(|range| range.used_for == RangeUse::Ports).map(|range| range.name.to_string());
    names
        .find(|name| wanted.is_none_or(|wanted| name == wanted))
        .context("the cluster has no such range of public ports")
}

/// A disk of the move that a machine can start from. Virtax asks a registry that refuses, as Docker Hub does after many
/// downloads, for as long as it takes. A person can do better than wait for that, if they are told why.
pub async fn from_image(client: &Client, of: &str, image: &str, name: String) -> Result<DiskId> {
    const PATIENCE: Duration = Duration::from_secs(60);
    let id = client.disks().from_image(image).name(name).label(PART_OF, of).await?.id;
    let disk = client.disk(&id);
    let why = loop {
        let state = match tokio::time::timeout(PATIENCE, disk.ready()).await {
            Ok(made) => made?.state,
            Err(_) => disk.get().await?.state,
        };
        match state {
            DiskState::Ready => return Ok(id),
            DiskState::Failed { why } | DiskState::Making { waiting: Some(why) } => break why,
            // It is still on its way here.
            DiskState::Making { waiting: None } => {}
        }
    };
    let other = ELSEWHERE.iter().find(|other| **other != image).unwrap_or(&ELSEWHERE[0]);
    bail!("Virtax does not get the image {image}: {why}. `--image` takes one from elsewhere, such as {other}")
}

/// The machine that was waited for, if it runs.
pub fn arrived(machine: Arrival, what: &str) -> Result<MachineId> {
    match machine {
        Arrival::Arrived(machine) => Ok(machine.id),
        Arrival::CalledOff { why, .. } => bail!("Virtax did not start {what}: {why}"),
        other => bail!("someone else changed {what} while it started: {other:?}"),
    }
}

fn opened(port: &PublicPort) -> Value {
    let inside = port.labels.get(LEADS_TO).and_then(|inside| inside.parse::<u16>().ok());
    json!({"port": inside, "udp": port.protocol == PortProtocol::Udp, "at": format!("{}:{}", port.address, port.port)})
}

/// The machine of a move that carries this label, `LANDING` or `SERVER`.
pub async fn server(client: &Client, label: &str, name: &str) -> Result<Option<MachineId>> {
    let mut all = client.machines().list().label(label, name).await?;
    // To take one of several for the server could bring back an old state of it.
    ensure!(all.len() < 2, "{} machines on this cluster are marked as {label}={name}", all.len());
    Ok(all.pop().map(|machine| machine.id))
}

/// Marks a machine that ran before the landing as the one that may become the server from now on.
pub async fn lands(client: &Client, name: &str, machine: &MachineId) -> Result<()> {
    // These are all the labels that it has from then on.
    let marked = client.machine(machine).update().label(PART_OF, name).label(LANDING, name);
    marked.await.context("marking the machine that lands")?;
    Ok(())
}

/// Removes the machines of landings that were called off, if some are still there. Only for when it is known that the old
/// server serves.
pub async fn sweep(client: &Client, name: &str) -> Result<()> {
    for machine in client.machines().list().label(LANDING, name).await? {
        remove(client, &machine.id, &[]).await?;
    }
    Ok(())
}

/// Fails if a server of that name has landed and may serve, also when that cannot be found out.
pub async fn none_serves(client: &Client, name: &str) -> Result<()> {
    let serves = server(client, SERVER, name).await?;
    ensure!(serves.is_none(), "the new server was opened meanwhile, and `touchdown settle` finds out how that ended");
    Ok(())
}

/// Has the new server serve, and answers where. The old one has to be fenced by then. This may be done again when it was
/// not done to the end, and finds what is left to do by the labels.
pub async fn open_up(client: &Client, name: &str, server: &MachineId) -> Result<Vec<Value>> {
    let machine = client.machine(server);
    // Before anything can reach it: from this label on it is the server, and there is no way back.
    machine.update().label(SERVER, name).await.context("marking the machine as the server")?;
    let ports = client.ports().list().label(PART_OF, name).await?;
    let ports: Vec<(PublicPort, u16)> = ports
        .into_iter()
        .filter_map(|port| {
            let inside = port.labels.get(LEADS_TO)?.parse().ok()?;
            Some((port, inside))
        })
        .collect();
    // The rest is in any order, so at once: each is written to the cluster's disk, which may be a busy one.
    let out = async { machine.egress(NET, Egress::Everything).await.context("letting the server reach others") };
    let pointed = ports.iter().map(|(port, inside)| {
        let (port, target) = (client.port(&port.id), Target::new(server, NET, *inside));
        tokio::spawn(async move { port.point(Some(target)).await })
    });
    let pointed: Vec<_> = pointed.collect();
    let led = async {
        let mut all = Ok(());
        for pointed in pointed {
            // The others are waited for too, as whoever tries again must not do so beside them.
            all = all.and(pointed.await?.map(drop).context("leading a public port to the server"));
        }
        all
    };
    let (out, led) = tokio::join!(out, led);
    out.and(led)?;
    Ok(ports.iter().map(|(port, _)| port).filter(|port| !for_the_old(port)).map(opened).collect())
}

/// Where a server that has landed can be reached.
pub async fn opened_for(client: &Client, name: &str) -> Result<Vec<Value>> {
    let ports = client.ports().list().label(SERVER, name).await?;
    Ok(ports.iter().filter(|port| !for_the_old(port)).map(opened).collect())
}

/// The end of the tunnel, which is nobody else's business.
fn for_the_old(port: &PublicPort) -> bool {
    port.protocol == PortProtocol::Udp && port.labels.get(LEADS_TO).is_some_and(|to| *to == tunnel::PORT.to_string())
}

/// Whether the new server runs and is meant to. Somebody may have stopped it, and it may still be on its way there. If it is
/// on its way to running, that is waited for.
pub async fn runs(client: &Client, server: &MachineId) -> Result<bool> {
    let runs = client.machine(server).get().await?.wanted == Phase::Running;
    if runs {
        arrive(client, server, Phase::Running).await?;
    }
    Ok(runs)
}

/// Waits until a machine is in this phase.
async fn arrive(client: &Client, server: &MachineId, phase: Phase) -> Result<()> {
    const LONGEST: Duration = Duration::from_secs(120);
    let machine = client.machine(server);
    let there = tokio::time::timeout(LONGEST, machine.until(phase)).await;
    there.with_context(|| format!("the new server is still not {phase} after {} s", LONGEST.as_secs()))??;
    Ok(())
}

/// Starts the new server again. The old one has to be fenced by then.
pub async fn start(client: &Client, server: &MachineId) -> Result<()> {
    let machine = client.machine(server);
    let wanted = machine.get().await?.wanted;
    arrive(client, server, wanted).await?;
    let step = match wanted {
        // Somebody else was faster.
        Phase::Running => return Ok(()),
        Phase::Paused => machine.resume(),
        Phase::Hibernated => machine.wake(),
        _ => machine.start(),
    };
    arrived(step.wait().await.context("starting the new server again")?, "the new server").map(drop)
}

/// Marks what the server has as its own, so that it stays when the move is cleaned up.
pub async fn hand_over(client: &Client, name: &str, server: &MachineId) -> Result<()> {
    let machine = client.machine(server).get().await?;
    for block in machine.shape.blocks() {
        client.disk(&block.disk).update().label(SERVER, name).await.context("marking a disk as the server's")?;
    }
    for net in machine.shape.nets() {
        client.network(&net.network).update().label(SERVER, name).await.context("marking the server's network")?;
    }
    for port in client.ports().list().label(PART_OF, name).await? {
        if let Some(inside) = port.labels.get(LEADS_TO) {
            let marked = client.port(&port.id).update().label(SERVER, name).label(LEADS_TO, inside);
            marked.await.context("marking a public port as the server's")?;
        }
    }
    Ok(())
}

/// Gives back what led people to a server that is gone for good, and answers how many things that were. Disks that are still
/// there stay, as they have what it did since it landed. They are the second answer.
pub async fn forget(client: &Client, name: &str) -> Result<(usize, Vec<String>)> {
    let (ports, networks) =
        (client.ports().list().label(SERVER, name).await?, client.networks().list().label(SERVER, name).await?);
    // A machine is marked before what leads to it is. So asked in this order, none of it can be that of one that serves.
    none_serves(client, name).await?;
    // One that cannot be removed does not keep the rest from it.
    let mut why = Vec::new();
    for port in &ports {
        why.extend(client.port(&port.id).release().await.err().map(|why| format!("a public port: {why}")));
    }
    for network in &networks {
        why.extend(client.network(&network.id).remove().await.err().map(|why| format!("a network: {why}")));
    }
    ensure!(why.is_empty(), "the new server is gone, but not all that led to it: {}", why.join("; "));
    let disks = client.disks().list().label(SERVER, name).await?;
    Ok((ports.len() + networks.len(), disks.into_iter().map(|disk| disk.id.to_string()).collect()))
}

/// Stops a machine that is to be removed. Another `touchdown` may have made it the server since it was looked at, so it is
/// looked at again: what is stopped and not marked by then has served nobody. One that is marked is started again.
async fn stop_for_good(client: &Client, machine: &MachineId) -> Result<()> {
    let handle = client.machine(machine);
    // It may have stopped by itself, and then this is refused.
    let _ = handle.stop().force().wait().await;
    if handle.get().await.context("looking at a machine before it is removed")?.labels.contains_key(SERVER) {
        start(client, machine).await?;
        bail!("the new server was opened meanwhile, and `touchdown settle` finds out how that ended");
    }
    Ok(())
}

/// Stops a machine and removes it, with these of its disks.
pub async fn remove(client: &Client, machine: &MachineId, disks: &[DiskId]) -> Result<()> {
    stop_for_good(client, machine).await?;
    client.machine(machine).remove().await.context("removing a machine")?;
    for disk in disks {
        client.disk(disk).remove().await.context("removing the disk of a machine")?;
    }
    Ok(())
}

/// All that carries a move's name.
struct Things {
    ports: Vec<PublicPort>,
    machines: Vec<Machine>,
    disks: Vec<Disk>,
    networks: Vec<Network>,
}

impl Things {
    async fn of(client: &Client, name: &str) -> Result<Self> {
        Ok(Self {
            ports: client.ports().list().label(PART_OF, name).await?,
            machines: client.machines().list().label(PART_OF, name).await?,
            disks: client.disks().list().label(PART_OF, name).await?,
            networks: client.networks().list().label(PART_OF, name).await?,
        })
    }

    fn count(&self) -> usize {
        self.ports.len() + self.machines.len() + self.disks.len() + self.networks.len()
    }
}

/// Removes what a move has on Virtax, and answers how many things that were. The copies it made stay, and so does a
/// server that has landed.
pub async fn clear(client: &Client, name: &str) -> Result<usize> {
    // It may not be open yet, and its things not all be marked as its own. Once they are, it is its owner's, who may have
    // changed it since.
    if Things::of(client, name).await?.count() > 0
        && let Some(server) = server(client, SERVER, name).await?
    {
        open_up(client, name, &server).await?;
        hand_over(client, name, &server).await?;
    }
    let things = Things::of(client, name).await?;
    // Before anything is given back, as one that turns out to be the server needs all of it. So does one that cannot be removed.
    let (landing, rest): (Vec<_>, Vec<_>) =
        things.machines.iter().partition(|machine| machine.labels.contains_key(LANDING));
    for machine in landing {
        remove(client, &machine.id, &[]).await?;
    }
    // One that cannot be removed does not keep the rest from it.
    let mut why = Vec::new();
    for port in &things.ports {
        why.extend(client.port(&port.id).release().await.err().map(|why| format!("a port: {why}")));
    }
    for machine in rest {
        let machine = client.machine(&machine.id);
        // It may have stopped by itself, and then this is refused.
        let _ = machine.stop().force().wait().await;
        // Without its disks, as someone may have given it one that is not ours to remove.
        why.extend(machine.remove().await.err().map(|why| format!("a machine: {why}")));
    }
    for disk in &things.disks {
        why.extend(client.disk(&disk.id).remove().await.err().map(|why| format!("a disk: {why}")));
    }
    for network in &things.networks {
        why.extend(client.network(&network.id).remove().await.err().map(|why| format!("a network: {why}")));
    }
    ensure!(why.is_empty(), "not all could be removed from Virtax: {}", why.join("; "));
    Ok(things.count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_to_open_are_read() {
        let of = |text| Opening::read(text).unwrap();
        assert_eq!(of("80"), Opening { port: 80, udp: false, public: None });
        assert_eq!(of("80=30080"), Opening { port: 80, udp: false, public: Some(30080) });
        assert_eq!(of("53/udp=30053"), Opening { port: 53, udp: true, public: Some(30053) });
        assert_eq!(of("443/tcp"), Opening { port: 443, udp: false, public: None });
        for wrong in ["", "http", "80=", "=80", "80/sctp", "70000", "80:30080"] {
            assert!(Opening::read(wrong).is_err(), "{wrong}");
        }
    }
}

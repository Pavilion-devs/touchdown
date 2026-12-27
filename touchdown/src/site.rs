//! What a move has on Virtax: a network of its own, the receiver's machine, the disk it writes, and a public port that
//! leads to it.
//!
//! All of it carries the move's name as a label. So nothing has to be remembered to clean up after a move, not even
//! after one whose `touchdown` was killed.

use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use virtax::{
    Arrival, Block, Bytes, Client, Disk, DiskId, Egress, Machine, MachineId, Net, Network, PortProtocol, PublicPort,
    RangeUse, Size, Target, WhenItEnds,
};

/// On what a move needs until it is over.
pub const PART_OF: &str = "touchdown";
/// On the disks it leaves behind.
const COPY_OF: &str = "touchdown-copy";
/// The disk's name in the receiver's machine.
pub const REPLICA: &str = "replica";
const PORT: u16 = 9000;
/// The receiver is sent into the running machine, so it does not have to be in an image or in a registry.
const RECEIVER: &str = "/touchdown-receiver";
const KEY: &str = "/touchdown-key";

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
}

pub struct Site {
    client: Client,
    name: String,
    replica: DiskId,
    machine: MachineId,
    /// Where the server finds the receiver.
    pub receiver: String,
}

impl Site {
    /// Makes it all, or leaves nothing behind.
    pub async fn open(client: &Client, plan: &Plan, receiver: Vec<u8>) -> Result<Self> {
        ensure!(
            Things::of(client, &plan.name).await?.count() == 0,
            "a move called {0} is on this cluster already: `touchdown abort {0}` removes it",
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
        let ranges = client.ranges().list().await?;
        let range = ranges
            .iter()
            .filter(|range| range.used_for == RangeUse::Ports)
            .find(|range| plan.range.as_ref().is_none_or(|wanted| range.name.to_string() == *wanted))
            .context("the cluster has no such range of public ports")?;

        let network = client.networks().create().name(format!("{name}-move")).label(PART_OF, name).await?;
        let boot = client.disks().from_image(&plan.image).name(format!("{name}-receiver")).label(PART_OF, name).wait();
        let replica = client
            .disks()
            .create(Bytes::mib(plan.size.div_ceil(1 << 20)))
            .name(format!("{name}-{REPLICA}"))
            .label(PART_OF, name)
            .wait();
        // Both to their end, as what is still being made cannot be found and removed.
        let (boot, replica) = tokio::join!(boot, replica);
        let (boot, replica) = (boot?, replica?);

        let wait_for_it = format!("until [ -x {RECEIVER} ]; do sleep 0.1; done; exec {RECEIVER} 0.0.0.0:{PORT} < {KEY}");
        let machine = client
            .machines()
            // It keeps 17 bytes for each chunk of 64 KiB.
            .create_oci(&boot.id, Size::new(2, Bytes::mib(384 + (plan.size >> 31))))
            .name(format!("{name}-receiver"))
            .label(PART_OF, name)
            .command(["/bin/sh", "-c", &wait_for_it])
            .when_it_ends(WhenItEnds::RestartOnFailure)
            .block(Block::new(REPLICA, &replica.id))
            // It holds all of the server's data, and has nobody to tell.
            .net(Net::new("main", &network.id).egress(Egress::Nothing))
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

        let port = client
            .ports()
            .allocate(&range.name, PortProtocol::Tcp)
            .to(Target::new(&machine, "main", PORT))
            .from(plan.from.iter().cloned())
            .name(format!("{name}-receiver"))
            .label(PART_OF, name)
            .await?;
        Ok(Self {
            client: client.clone(),
            name: name.clone(),
            replica: replica.id,
            machine,
            receiver: format!("{}:{}", plan.at.as_ref().unwrap_or(&port.address), port.port),
        })
    }

    /// A disk with what the receiver's has at this moment. The receiver has to be told to write nothing until this
    /// answers. One that is not `kept` goes when the move is over.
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

/// The machine that was waited for, if it runs.
pub fn arrived(machine: Arrival, what: &str) -> Result<MachineId> {
    match machine {
        Arrival::Arrived(machine) => Ok(machine.id),
        Arrival::CalledOff { why, .. } => bail!("Virtax did not start {what}: {why}"),
        other => bail!("someone else changed {what} while it started: {other:?}"),
    }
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

/// Removes what a move has on Virtax, and answers how many things that were. The copies it made stay.
pub async fn clear(client: &Client, name: &str) -> Result<usize> {
    let things = Things::of(client, name).await?;
    // One that cannot be removed does not keep the rest from it.
    let mut why = Vec::new();
    for port in &things.ports {
        why.extend(client.port(&port.id).release().await.err().map(|why| format!("a port: {why}")));
    }
    for machine in &things.machines {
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

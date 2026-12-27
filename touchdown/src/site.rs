//! What a move has on Virtax: a network of its own, the receiver's machine, the disk it writes, and a public port that
//! leads to it.
//!
//! All of it carries the move's name as a label. So nothing has to be remembered to clean up after a move, not even
//! after one whose `touchdown` was killed.

use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use virtax::{
    Arrival, Block, Bytes, Client, DiskId, Egress, MachineId, Net, PortProtocol, RangeUse, RemoveDisks, Size, Target,
    WhenItEnds,
};

/// On what a move needs until it is over.
const PART_OF: &str = "touchdown";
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
            client.machines().list().label(PART_OF, &plan.name).await?.is_empty(),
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
        let (boot, replica) = tokio::try_join!(boot, replica)?;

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
        let machine = match machine {
            Arrival::Arrived(machine) => machine.id,
            Arrival::CalledOff { why, .. } => bail!("Virtax did not start the receiver's machine: {why}"),
            other => bail!("someone else changed the receiver's machine while it started: {other:?}"),
        };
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
    /// answers.
    pub async fn copy(&self, name: &str) -> Result<DiskId> {
        let copy = self.client.disk(&self.replica).copy().name(name).label(COPY_OF, &self.name).wait().await?;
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

/// Removes what a move has on Virtax, and answers how many things that were. The copies it made stay.
pub async fn clear(client: &Client, name: &str) -> Result<usize> {
    let mut gone = 0;
    for port in client.ports().list().label(PART_OF, name).await? {
        client.port(&port.id).release().await?;
        gone += 1;
    }
    for machine in client.machines().list().label(PART_OF, name).await? {
        let machine = client.machine(&machine.id);
        // It may have stopped by itself, and then this is refused.
        let stopped = machine.stop().force().wait().await;
        let removed = machine.remove().disks(RemoveDisks::All).await;
        removed.with_context(|| format!("removing a machine that was to stop: {stopped:?}"))?;
        gone += 1;
    }
    for disk in client.disks().list().label(PART_OF, name).await? {
        client.disk(&disk.id).remove().await?;
        gone += 1;
    }
    for network in client.networks().list().label(PART_OF, name).await? {
        client.network(&network.id).remove().await?;
        gone += 1;
    }
    Ok(gone)
}

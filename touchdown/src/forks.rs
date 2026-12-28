//! Running copies of a server that has landed, all out of one moment of it, with its memory: to try an update on, or to
//! look at something that went wrong. Its old host could do nothing of the kind.
//!
//! Such a copy does not know that it is one. It has the server's open connections and its keys, also those of the tunnel by
//! which the old server passes people on. If it could send anything, the old server would hear from it, take it for the new
//! server, and lead people there. So its network has no way out from the first moment on, and that is not an option.

use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use tokio::task::JoinSet;
use virtax::{Block, Client, Egress, Net, Point, PointState, PortProtocol, Ports, Target};

use crate::hangar;
use crate::site::{self, NET, Opening, SERVER};

/// On all that belongs to the copies of a server, with its name.
const FORK: &str = "touchdown-fork";
/// The block of a point that a machine starts from.
const BOOT: &str = "boot";

/// Takes one moment of the server and starts so many copies of it, or leaves nothing behind.
pub async fn make(
    client: &Client,
    name: &str,
    copies: usize,
    open: &[Opening],
    range: Option<&str>,
    say: &(dyn Fn(&Value) + Sync),
) -> Result<()> {
    let server = site::server(client, SERVER, name).await?;
    let server = server.with_context(|| format!("no server called {name} has landed on this cluster"))?;
    // A point is the first that is made of them, and the last that is removed. A disk may stay if that went wrong.
    let there = client.points().list().label(FORK, name).await?.len()
        + client.machines().list().label(FORK, name).await?.len()
        + client.disks().list().label(FORK, name).await?.len();
    ensure!(there == 0, "there are copies of {name} already: `touchdown fork {name} --end` removes them");
    let range = if open.is_empty() { None } else { Some(site::range(client, range).await?) };

    let began = Instant::now();
    let made = async {
        let point = client.machine(&server).capture().name(format!("{name}-fork")).label(FORK, name).wait().await;
        let point = point.context("taking a moment of the server")?;
        if let PointState::Failed { why } = &point.state {
            bail!("Virtax could not keep that moment of the server: {why}");
        }
        say(&json!({"event": "captured", "name": name, "seconds": began.elapsed().as_secs_f64()}));
        let mut all = JoinSet::new();
        for number in 1..=copies {
            let (client, point, open, range) = (client.clone(), point.clone(), open.to_vec(), range.clone());
            let name = name.to_owned();
            all.spawn(async move { one(&client, &point, &name, number, &open, range.as_deref()).await });
        }
        // All to their end, as what is still being made cannot be found and removed.
        let mut why = None;
        while let Some(one) = all.join_next().await {
            match one.map_err(anyhow::Error::from).and_then(|one| one) {
                Ok(mut copy) => {
                    copy["event"] = json!("forked");
                    copy["seconds"] = json!(began.elapsed().as_secs_f64());
                    say(&copy);
                }
                Err(failed) => why = why.or(Some(failed)),
            }
        }
        why.map_or(Ok(()), Err)
    };
    // Whoever stops this has to wait for what is being made right now, or it would stay. A second Ctrl-C does not wait.
    let mut made = std::pin::pin!(made);
    let mut made = tokio::select! {
        made = &mut made => made,
        _ = tokio::signal::ctrl_c() => {
            say(&json!({"event": "ending_forks", "name": name}));
            tokio::select! {
                made = &mut made => made.and(Err(anyhow!("told to stop"))),
                _ = tokio::signal::ctrl_c() => bail!("not all was removed: `touchdown fork {name} --end` does that"),
            }
        }
    };
    if made.is_err()
        && let Err(also) = end(client, name).await
    {
        made =
            made.with_context(|| format!("{also:#}. `touchdown fork {name} --end` tries again. This was the reason"));
    }
    made
}

async fn one(
    client: &Client,
    point: &Point,
    of: &str,
    number: usize,
    open: &[Opening],
    range: Option<&str>,
) -> Result<Value> {
    let name = format!("{of}-fork-{number}");
    let mut boot = None;
    let mut blocks = Vec::new();
    for frozen in &point.disks {
        let copy = client.disk(&frozen.disk).copy().name(&name).label(FORK, of).wait().await;
        let copy = copy.with_context(|| format!("copying the server's disk {}", frozen.name))?.id;
        if frozen.name == BOOT {
            boot = Some(copy);
        } else {
            blocks.push(Block::new(&frozen.name, &copy));
        }
    }
    let network = client.networks().create().name(&name).label(FORK, of).await.context("a network of its own")?;
    let machine = client.machines().create_from_point(&point.id, &boot.context("the server has no boot disk")?);
    let mut machine = machine.name(&name).label(FORK, of).net(Net::new(NET, &network.id).egress(Egress::Nothing));
    for block in blocks {
        machine = machine.block(block);
    }
    let machine = site::arrived(machine.wait().await?, "a copy of the server")?;
    let mut at = Vec::new();
    for opening in open {
        let protocol = if opening.udp { PortProtocol::Udp } else { PortProtocol::Tcp };
        let mut port = client.ports().allocate(range.context("no range")?, protocol);
        if let Some(public) = opening.public {
            port = port.port(Ports::One(public));
        }
        let port = port.to(Target::new(&machine, NET, opening.port)).name(&name).label(FORK, of).await;
        let port = port.with_context(|| format!("a public port for the copy's port {}", opening.port))?;
        let udp = opening.udp;
        at.push(json!({"port": opening.port, "udp": udp, "at": format!("{}:{}", port.address, port.port)}));
    }
    Ok(json!({"name": name, "machine": machine.to_string(), "open": at}))
}

/// Removes all copies of a server, and answers how many there were. The server itself is not touched.
pub async fn end(client: &Client, name: &str) -> Result<usize> {
    // One that cannot be removed does not keep the rest from it.
    let mut why = Vec::new();
    for port in client.ports().list().label(FORK, name).await? {
        why.extend(client.port(&port.id).release().await.err().map(|why| format!("a port: {why}")));
    }
    let machines = client.machines().list().label(FORK, name).await?;
    for machine in &machines {
        why.extend(site::remove(client, &machine.id, &[]).await.err().map(|why| format!("a machine: {why:#}")));
    }
    for disk in client.disks().list().label(FORK, name).await? {
        let gone = hangar::let_go(|| async { client.disk(&disk.id).remove().await }).await;
        why.extend(gone.err().map(|why| format!("a disk: {why}")));
    }
    for network in client.networks().list().label(FORK, name).await? {
        why.extend(client.network(&network.id).remove().await.err().map(|why| format!("a network: {why}")));
    }
    for point in client.points().list().label(FORK, name).await? {
        why.extend(client.point(&point.id).remove().await.err().map(|why| format!("the server's moment: {why}")));
    }
    ensure!(why.is_empty(), "not all could be removed from Virtax: {}", why.join("; "));
    Ok(machines.len())
}

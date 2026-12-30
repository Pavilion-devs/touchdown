//! What a running server is seen to be.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Facts {
    /// Such as `Debian GNU/Linux 12 (bookworm)`.
    pub system: String,
    pub kernel: String,
    pub host: String,
    /// Whether it was started by UEFI, and not by a BIOS.
    pub efi: bool,
    pub cpus: u32,
    /// In bytes, as the kernel counts it.
    pub memory: u64,
    /// systemd's word for the whole: `running`, `degraded`, `maintenance` and others.
    pub state: String,
    /// The network card with the way out.
    pub card: Option<Card>,
    /// What was said about the network last, when there is no address.
    pub no_address: String,
    pub units: Vec<Unit>,
    pub ports: Vec<Port>,
    /// What is mounted, but for what only lives in memory.
    pub mounts: Vec<Mount>,
    pub fstab: Vec<Wanted>,
    pub checks: Vec<Check>,
    /// What a copy waited for until it had all that the old server has, the longest first.
    pub chain: Vec<Step>,
    /// The settings that name one of the server's addresses, by address.
    pub named: BTreeMap<String, Vec<String>>,
    /// How many connections its kernel keeps track of at the most, if it does that at all. It does once a firewall asks for
    /// what belongs to a connection, or once something is led elsewhere, as to a container.
    pub tracks: Option<u32>,
}

/// One thing that others had to wait for as a server started.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Step {
    /// A unit of systemd.
    pub name: String,
    pub seconds: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Card {
    pub name: String,
    pub hardware: String,
    /// IPv4 addresses, without the width of their networks.
    pub addresses: Vec<String>,
    /// Whether it is a card, and not a bridge or a bond over some.
    pub real: bool,
}

/// A unit of systemd that runs, or that should.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Unit {
    /// With its kind, such as `nginx.service`.
    pub name: String,
    pub state: State,
    /// Whether it does one thing and ends, so that it is chance whether it is seen to run.
    pub once: bool,
    pub started: Started,
    /// What it said last, when it failed.
    pub why: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Runs,
    Failed,
    #[default]
    Other,
}

/// What starts a unit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Started {
    /// The start of the server.
    Boot,
    /// Somebody did, and nothing else will.
    Hand,
    /// Something that needs it, when it does.
    #[default]
    Need,
}

/// Something that waits for others to connect.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Port {
    pub udp: bool,
    pub address: String,
    pub port: u16,
    pub program: String,
    /// The unit of systemd that it belongs to. A program that someone started by hand is in the `.scope` of a login.
    pub unit: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mount {
    pub at: String,
    pub kind: String,
    /// What is mounted, such as `sda1` or `nas:/export`.
    pub what: String,
}

/// A line of `/etc/fstab`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wanted {
    /// As it is written there, such as `UUID=…`.
    pub what: String,
    pub at: String,
    /// The device that this is on the server that was looked at, such as `sda1`. Empty when there is none.
    pub device: String,
}

/// A command of the user's that has to succeed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Check {
    pub command: String,
    pub passed: bool,
    pub said: String,
}

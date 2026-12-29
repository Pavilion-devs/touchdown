//! Sees to it that the old server and the new one never both serve, whatever breaks and whenever.
//!
//! *The fence* keeps everyone from the old server. It is put in place, open, and goes up right before the server's writes
//! are held. So whatever a client was told by this server, it was told before the last cut, also by a program that says
//! "done" first and writes later. It stays when the agent ends: its programs and maps are pinned, so that they last as
//! long as the server runs. A unit of systemd puts it up again when the server starts, from before the server is held
//! until a landing is called off. So a server that loses its power in the middle comes back fenced, and serves nobody
//! until it is known how the landing ended.
//!
//! *The decision* is one entry in a map of the kernel, which takes the first and refuses all others. The agent writes
//! `COMMITTED` when the server was held until then. Anyone who does not hear of that, as the agent or the connection to it
//! is gone or the time is up, writes `CALLED_OFF`, which also opens the fence at once. Who comes second finds out how it
//! ended. So there is one answer, and an order that arrives late does nothing.
//!
//! That entry goes with the server's memory. Once committed it is also written to the disk, but the server may lose its
//! power in the moment before that. A server that starts with a fence and finds no such mark does not know how it ended,
//! and says so. Then it is up to `touchdown` to make sure that nobody else serves before it has the fence taken away.
//!
//! Several may be at it at once: the agents of two landings, their watchdogs, and whoever asks how it ended. So a fence is
//! put in place and taken away by one at a time (`only_one`), and each says whose it is. Neither is needed to decide, nor to
//! let the server's writes go on, as those must never wait for anybody.

use std::fs;
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use aya::maps::{Array, HashMap, Map, MapData, MapError};
use aya::programs::links::FdLink;
use aya::programs::{CgroupAttachMode, CgroupSkb, CgroupSkbAttachType};
use aya::{EbpfLoader, Pod, include_bytes_aligned};
use touchdown_wire::FENCE;
use touchdown_wire::tunnel::End;

use crate::way;

static PROGRAMS: &[u8] = include_bytes_aligned!(concat!(env!("OUT_DIR"), "/touchdown-fence-ebpf"));

/// Where all of it is pinned, in memory.
pub const PINS: &str = "/sys/fs/bpf/touchdown";
/// What has to outlast a start of the server.
const WANTED: &str = FENCE[0];
const UNIT: &str = FENCE[1];
const KEPT: &str = FENCE[2];
const WAY_WANTED: &str = FENCE[3];
const WAY_UNIT: &str = FENCE[4];
/// How to pass people on, with the keys of the tunnel.
const WAY: &str = "/etc/touchdown-fence/way.json";
/// There once a landing was committed, for the next start of the server.
const MARK: &str = "/etc/touchdown-fence/committed";
/// Whose fence it is that goes up at the next start.
const OF: &str = "/etc/touchdown-fence/of";
/// In memory, as a file on the disk could not be opened while that is held.
const ONE: &str = "/run/touchdown-fence.lock";

/// What `RAISED` is when the fence was put up at the server's start. For the programs it is as good as any but nought.
const AT_START: u32 = 2;

/// As `agent/ebpf/src/fence.rs` has it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Friend {
    address: [u8; 16],
    version: u16,
    port: u16,
}

// SAFETY: plain numbers without gaps.
unsafe impl Pod for Friend {}

impl Friend {
    /// From the four words that sshd says of a connection: the address and port of who came, and then the server's own.
    pub fn read(ssh: &str) -> Result<Self> {
        let words: Vec<&str> = ssh.split_whitespace().collect();
        let [from, _, _, port] = words[..] else {
            bail!(
                "sshd did not say where the connection to this server comes from, so a fence would shut out that too"
            );
        };
        // Without the card that a local address of IPv6 comes with.
        let from: IpAddr = from.split('%').next().unwrap_or(from).parse().context(from.to_owned())?;
        Ok(Self::at(from, port.parse()?))
    }

    pub fn at(address: IpAddr, port: u16) -> Self {
        let ip = address.to_canonical();
        let mut address = [0; 16];
        let version = match ip {
            IpAddr::V4(four) => {
                address[..4].copy_from_slice(&four.octets());
                4
            }
            IpAddr::V6(six) => {
                address = six.octets();
                6
            }
        };
        Self { address, version, port }
    }

    /// The receiver, by IPv4 and by IPv6.
    fn receivers(addresses: &[SocketAddr]) -> [Self; 2] {
        let all = addresses.iter().map(|to| Self::at(to.ip(), to.port()));
        [4, 6].map(|version| all.clone().find(|to| to.version == version).unwrap_or_default())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Decision {
    Committed = 1,
    CalledOff = 2,
}

pub struct Fence {
    raised: Array<MapData, u32>,
    seen: Array<MapData, u64>,
    decision: HashMap<MapData, u32, u32>,
}

/// Until this is dropped, nobody else puts a fence in place or takes one away. Else one who finds none and then cleans up
/// could take away one that came in between, and after a wait for the disk even one of a server that has moved.
pub fn only_one() -> Result<fs::File> {
    const LONGEST: Duration = Duration::from_secs(20);
    let one = fs::File::create(ONE).context(ONE)?;
    let began = Instant::now();
    while let Err(why) = one.try_lock() {
        ensure!(matches!(why, fs::TryLockError::WouldBlock), "{ONE}: {why}");
        ensure!(began.elapsed() < LONGEST, "another landing puts up its fence on this server, or takes it away");
        thread::sleep(Duration::from_millis(20));
    }
    Ok(one)
}

impl Fence {
    /// Puts it in place, open. `ssh` is what sshd says of the connection that may still come when it is up, and `receiver`
    /// where the last blocks go. `far` is where the tunnel to the new server leads, if there is one, and `of` says whose
    /// fence it is.
    pub fn build(ssh: &str, receiver: &[SocketAddr], far: Option<SocketAddr>, of: Option<&str>) -> Result<Self> {
        let friend = Friend::read(ssh)?;
        ensure!(
            !Path::new(PINS).exists(),
            "there is a fence on this server from another landing: `touchdown settle` finds out how that ended"
        );
        // On a server that still has the older kind of these groups too, the one that counts has a folder of its own.
        let groups = ["/sys/fs/cgroup/unified", "/sys/fs/cgroup"];
        let groups = groups.into_iter().find(|at| Path::new(at).join("cgroup.controllers").exists());
        let groups = fs::File::open(groups.context("this server has no cgroups of the second version")?)?;
        let mut programs = EbpfLoader::new()
            .override_global("FRIEND", &friend, true)
            .override_global("RECEIVER", &Friend::receivers(receiver), true)
            .override_global("FAR", &far.map(|far| Friend::at(far.ip(), far.port())).unwrap_or_default(), true)
            .load(PROGRAMS)
            .context("loading the fence into the kernel")?;
        fs::create_dir(PINS).with_context(|| format!("{PINS}: is the kernel's own filesystem for this there?"))?;
        let built = (|| {
            // Nothing but folders and what belongs to the kernel can be kept there.
            of.map_or(Ok(()), |of| fs::create_dir(Path::new(PINS).join(of))).context("saying whose fence it is")?;
            for name in ["RAISED", "SEEN", "DECISION", UNSAID] {
                let map = programs.map_mut(name).with_context(|| format!("the fence has no map {name}"))?;
                map.pin(Path::new(PINS).join(name)).with_context(|| format!("keeping {name}"))?;
            }
            for (name, way) in [("fence_out", CgroupSkbAttachType::Egress), ("fence_in", CgroupSkbAttachType::Ingress)]
            {
                let program: &mut CgroupSkb = programs.program_mut(name).context("a program is missing")?.try_into()?;
                program.load().with_context(|| format!("the kernel refused {name}"))?;
                // A link always leaves room for the programs of others, and the kernel refuses one that asks for it.
                let link = program.attach(&groups, way, CgroupAttachMode::Single)?;
                let link: FdLink = program.take_link(link)?.try_into().context("this kernel is too old for a fence")?;
                link.pin(Path::new(PINS).join(name)).with_context(|| format!("keeping {name}"))?;
            }
            Self::there().transpose().context("the fence is gone")?
        })();
        if built.is_err() {
            let _ = unpin();
        }
        built
    }

    /// The one that is in place, if there is one.
    pub fn there() -> Result<Option<Self>> {
        if !Path::new(PINS).join("fence_in").exists() {
            return Ok(None);
        }
        let map = |name: &str| MapData::from_pin(Path::new(PINS).join(name)).with_context(|| name.to_owned());
        Ok(Some(Self {
            raised: Map::Array(map("RAISED")?).try_into()?,
            seen: Map::Array(map("SEEN")?).try_into()?,
            decision: Map::HashMap(map("DECISION")?).try_into()?,
        }))
    }

    /// Waits until packets went through it in both directions. The agent's own do all the time, so if none are seen, the
    /// fence would not keep any out either.
    pub fn prove(&self) -> Result<()> {
        let began = Instant::now();
        while [0, 1].iter().any(|way| self.seen.get(way, 0).unwrap_or(0) == 0) {
            ensure!(
                began.elapsed() < Duration::from_secs(10),
                "packets go past the fence, so it would keep nobody out"
            );
            thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    /// Puts it up or opens it, for as long as nothing is decided.
    pub fn raise(&mut self, up: bool) -> Result<()> {
        ensure!(
            !up || self.undecided(),
            "the landing was called off: somebody asked how it ended, or the server had been held for too long"
        );
        if up {
            // Of an earlier try, after which this server went on. So whoever knocked then got in here, and what was not said
            // was said again. Now, and not when that ended, as a processor may have been in the middle of adding to it.
            let mut unsaid = unsaid()?;
            for who in unsaid.keys().flatten().collect::<Vec<_>>() {
                let _ = unsaid.remove(&who);
            }
            if way::there() {
                way::forget()?;
            }
        }
        self.raised.set(0, &u32::from(up), 0)?;
        Ok(())
    }

    fn undecided(&self) -> bool {
        matches!(self.decision.get(&0, 0), Err(MapError::KeyNotFound))
    }

    /// Whether somebody has called the landing off. The agent hears of it from nobody else, and must not hold the server
    /// any longer then.
    pub fn called_off(&self) -> bool {
        self.decision.get(&0, 0).is_ok_and(|how| how == Decision::CalledOff as u32)
    }

    /// Whether it was put up at the server's start, and nobody has decided since.
    fn unsure(&self) -> Result<bool> {
        Ok(self.raised.get(&0, 0)? == AT_START && self.undecided())
    }

    /// Decides, unless that was done before, and answers what the decision is.
    pub fn decide(&mut self, how: Decision) -> Result<Decision> {
        const FIRST_ONLY: u64 = 1;
        match self.decision.insert(&0, &(how as u32), FIRST_ONLY) {
            Ok(()) => Ok(how),
            Err(why) => match self.decision.get(&0, 0) {
                Ok(1) => Ok(Decision::Committed),
                Ok(_) => Ok(Decision::CalledOff),
                Err(MapError::KeyNotFound) => Err(why).context("the kernel did not take the decision"),
                Err(why) => Err(why).context("asking how the landing ended"),
            },
        }
    }
}

/// What the kernel's part keeps of a connection on which something was said that did not get out, as `fence.rs` there has it.
pub type Unsaid = ([u32; 10], [u32; 5]);
const UNSAID: &str = "UNSAID";

/// All that was said to others while nothing got out.
pub fn unsaid() -> Result<HashMap<MapData, [u32; 10], [u32; 5]>> {
    Ok(Map::HashMap(MapData::from_pin(Path::new(PINS).join(UNSAID)).context(UNSAID)?).try_into()?)
}

/// Calls this agent's landing off, if there is one that was not decided. This touches nothing on the disk, so the watchdog
/// can do it while that stands still.
pub fn call_off(own: &str) -> Result<()> {
    match Fence::there()? {
        Some(_) if !is_of(own) => Ok(()),
        Some(mut fence) => fence.decide(Decision::CalledOff).map(drop),
        None => Ok(()),
    }
}

/// Whether the fence that is in place is the one of this agent.
fn is_of(own: &str) -> bool {
    Path::new(PINS).join(own).exists()
}

/// Takes the fence away, and before it what passes people on, as they are to come to this server again. What holds the
/// fence's programs goes first, as without them the rest does nothing.
fn unpin() -> Result<()> {
    if way::there() {
        way::remove()?;
    }
    let first = ["fence_in", "fence_out"].map(|name| Path::new(PINS).join(name));
    let rest: Vec<_> = fs::read_dir(PINS).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    for path in first.iter().chain(&rest) {
        let _ = fs::remove_file(path).or_else(|_| fs::remove_dir(path));
    }
    match fs::remove_dir(PINS) {
        Err(why) if Path::new(PINS).exists() => Err(why).context(PINS),
        _ => Ok(()),
    }
}

/// Has the server put up a fence when it starts, until the landing is called off, and pass people on once it was
/// committed. This goes to the disk, so it has to be done before the server is held.
pub fn keep(ssh: &str, end: Option<&End>, of: &str) -> Result<()> {
    Friend::read(ssh)?;
    // To systemd a percent sign means something else.
    let ssh = ssh.replace('%', "%%");
    let unit = format!(
        "# Touchdown moved this server to Virtax, or was about to when it stopped. `touchdown settle` finds out which.\n\
         [Unit]\nDescription=Keeps everyone from this server, as it moved to Virtax\nDefaultDependencies=no\n\
         Wants=network-pre.target\nBefore=network-pre.target\n\
         # Better no server than two.\nFailureAction=poweroff\n\n[Service]\nType=oneshot\nRemainAfterExit=yes\n\
         ExecStart={KEPT}/agent fence \"{ssh}\"\n"
    );
    fs::create_dir_all(KEPT)?;
    let write = |path: &str, bytes: &[u8], mode: u32| -> Result<()> {
        let mut file = fs::File::create(path).with_context(|| path.to_owned())?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.write_all(bytes)?;
        Ok(file.sync_all()?)
    };
    write(&format!("{KEPT}/agent"), &fs::read("/proc/self/exe")?, 0o700)?;
    write(OF, of.as_bytes(), 0o644)?;
    write(UNIT, unit.as_bytes(), 0o644)?;
    fs::create_dir_all(Path::new(WANTED).parent().context("no folder")?)?;
    if fs::symlink_metadata(WANTED).is_err() {
        symlink(UNIT, WANTED)?;
    }
    let Some(end) = end else {
        return Ok(());
    };
    // The card may come late, so this is tried until it is there. It does no harm to be late, as the fence is up.
    let unit = format!(
        "# Touchdown moved this server to Virtax.\n\
         [Unit]\nDescription=Passes on who still comes to this server, as it moved to Virtax\n\
         After=network.target\nStartLimitIntervalSec=0\nConditionPathExists={MARK}\n\n[Service]\nType=oneshot\n\
         RemainAfterExit=yes\nRestart=on-failure\nRestartSec=5\nExecStart={KEPT}/agent way \"{ssh}\"\n"
    );
    write(WAY, &serde_json::to_vec(end)?, 0o600)?;
    write(WAY_UNIT, unit.as_bytes(), 0o644)?;
    fs::create_dir_all(Path::new(WAY_WANTED).parent().context("no folder")?)?;
    if fs::symlink_metadata(WAY_WANTED).is_err() {
        symlink(WAY_UNIT, WAY_WANTED)?;
    }
    Ok(())
}

/// Whose fence it is that the server has kept: the agent that put it up, and the name of its move if there is one.
pub fn whose() -> String {
    fs::read_to_string(OF).unwrap_or_default()
}

/// How to pass people on, if that is wanted on this server.
pub fn kept() -> Result<Option<End>> {
    match fs::read(WAY) {
        Ok(end) => Ok(Some(serde_json::from_slice(&end).context(WAY)?)),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(why) => Err(why).context(WAY),
    }
}

/// Takes away what `keep` wrote. The link comes first, as that is what has the fence put up. The watchdog and someone who
/// asks how it ended may both be at it.
fn forget() -> Result<()> {
    let gone = |path: &str, removed: std::io::Result<()>| match removed {
        Err(why) if why.kind() != std::io::ErrorKind::NotFound => Err(why).context(path.to_owned()),
        _ => Ok(()),
    };
    for path in [WANTED, UNIT, WAY_WANTED, WAY_UNIT] {
        gone(path, fs::remove_file(path))?;
    }
    gone(KEPT, fs::remove_dir_all(KEPT))
}

/// Writes down that the landing was committed, once the server's disk takes writes again.
pub fn remember() -> Result<()> {
    let mut file = fs::File::create(MARK)?;
    // That the file is there is what counts, and on a full disk there may be no room for more.
    let _ = file.write_all(boot().as_bytes());
    file.sync_all()?;
    Ok(fs::File::open(KEPT)?.sync_all()?)
}

/// How many seconds ago the landing was committed, if this server has not started again since.
pub fn committed_ago() -> Option<u64> {
    let mark = fs::read_to_string(MARK).ok().filter(|mark| *mark == boot() && !mark.is_empty());
    let when = mark.and_then(|_| fs::metadata(MARK).and_then(|mark| mark.modified()).ok())?;
    when.elapsed().ok().map(|ago| ago.as_secs())
}

/// What the kernel calls this start of the server. It is another one each time.
fn boot() -> String {
    fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default()
}

/// What a server that starts does when it finds what `keep` wrote.
pub fn at_start(ssh: &str) -> Result<()> {
    // Better a fence that keeps the tunnel out than none.
    let far = kept().ok().flatten().and_then(|end| way::far(&end).ok());
    let mut fence = Fence::build(ssh, &[], far, None)?;
    fence.raised.set(0, &AT_START, 0)?;
    if Path::new(MARK).exists() {
        fence.decide(Decision::Committed)?;
    }
    Ok(())
}

/// For when it is known that another serves in this server's place, and this one may not have heard of it, as it lost its
/// power in the moment after that was decided.
pub fn moved() -> Result<()> {
    let _one = only_one()?;
    if !Path::new(KEPT).exists() {
        bail!("this server was not about to move, or was told that it stays");
    }
    let mut fence = match Fence::there()? {
        Some(fence) => fence,
        None => {
            at_start(&std::env::var("SSH_CONNECTION").unwrap_or_default())?;
            Fence::there()?.context("the fence is gone")?
        }
    };
    ensure!(fence.decide(Decision::Committed)? == Decision::Committed, "the landing was called off on this server");
    remember()
}

/// How a landing ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Settled {
    /// Another serves in this server's place, and it is fenced for good.
    Moved,
    /// It is as it was before.
    Stays,
    /// It is fenced, and does not know whether another serves.
    Unsure,
}

/// Finds out how a landing ended whose end nobody heard of, and calls it off if it did not. With `alone` it is known that
/// nobody serves in this server's place, and it goes back to work whatever was decided.
pub fn settle(alone: bool) -> Result<Settled> {
    let _one = only_one()?;
    settle_now(alone)
}

fn settle_now(alone: bool) -> Result<Settled> {
    if !alone {
        match Fence::there()? {
            Some(fence) if fence.unsure()? => return Ok(Settled::Unsure),
            Some(mut fence) => {
                if fence.decide(Decision::CalledOff)? == Decision::Committed {
                    return Ok(Settled::Moved);
                }
            }
            // It should have one, and this server should not be running without.
            None if Path::new(MARK).exists() => {
                at_start(&std::env::var("SSH_CONNECTION").unwrap_or_default())?;
                return Ok(Settled::Moved);
            }
            // `keep` writes this link last, and only then is the server held, which has the disk take all of it. So without
            // the link it lost its power before that, and nobody can have taken its place.
            None if fs::symlink_metadata(WANTED).is_ok() => return Ok(Settled::Unsure),
            None => {}
        }
    }
    // First what is on the disk: if that fails, the fence is as it was, and this can be tried again.
    forget()?;
    unpin()?;
    Ok(Settled::Stays)
}

/// The same for the agent of a landing and its watchdog, which leave the fence of another landing alone.
pub fn settle_own(own: &str) -> Result<()> {
    let _one = only_one()?;
    match Fence::there()? {
        Some(_) if !is_of(own) => Ok(()),
        // They were there since before it, so the server did not start again: somebody else has called the landing off.
        // What may be left of it on the disk would look like a loss of power, and close the server at its next start.
        None if !Path::new(MARK).exists() => {
            forget()?;
            unpin()
        }
        _ => settle_now(false).map(drop),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Loaded, and attached to nothing. The kernel checks a program only then, and may find it too large, which no compiler says.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_kernel_takes_the_fence() {
        // SAFETY: a plain call.
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let mut programs = EbpfLoader::new().load(PROGRAMS).unwrap();
        for name in ["fence_in", "fence_out"] {
            let program: &mut CgroupSkb = programs.program_mut(name).unwrap().try_into().unwrap();
            program.load().unwrap();
        }
    }

    #[test]
    fn who_came_over_ssh_is_the_friend() {
        let four = Friend::read("198.51.100.7 50122 192.0.2.10 22").unwrap();
        assert_eq!((&four.address[..4], four.version, four.port), (&[198, 51, 100, 7][..], 4, 22));
        assert_eq!(Friend::read("::ffff:198.51.100.7 50122 ::ffff:192.0.2.10 22").unwrap(), four);
        let six = Friend::read("fe80::1%eth0 50122 fe80::2%eth0 2222").unwrap();
        assert_eq!((six.address[0], six.address[15], six.version, six.port), (0xfe, 1, 6, 2222));
        for wrong in ["", "198.51.100.7", "here 1 there 22", "198.51.100.7 1 192.0.2.10 ssh"] {
            assert!(Friend::read(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_receiver_may_be_reached_either_way() {
        let to: Vec<SocketAddr> =
            ["[2001:db8::7]:30001", "198.51.100.7:30001"].iter().map(|at| at.parse().unwrap()).collect();
        let [four, six] = Friend::receivers(&to);
        assert_eq!((&four.address[..4], four.version, four.port), (&[198, 51, 100, 7][..], 4, 30001));
        assert_eq!((six.address[15], six.version, six.port), (7, 6, 30001));
        assert_eq!(Friend::receivers(&to[1..]), [four, Friend::default()]);
    }
}

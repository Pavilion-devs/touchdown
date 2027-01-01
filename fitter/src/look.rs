//! Looks at the server that this runs on, and changes nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::{Ipv4Addr, Ipv6Addr, UdpSocket};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use touchdown_fitter::facts::{Card, Check, Facts, Mount, Port, Started, State, Step, Unit, Wanted};
use touchdown_fitter::{chain, compare, settings};

/// What a command wrote, whether it succeeded or not. Nothing when there is no such command.
fn output(words: &[&str]) -> String {
    let ran = Command::new(words[0]).args(&words[1..]).env("LC_ALL", "C").env("SYSTEMD_COLORS", "0").output();
    ran.map(|ran| String::from_utf8_lossy(&ran.stdout).into_owned()).unwrap_or_default()
}

fn read(path: impl AsRef<Path>) -> String {
    fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

pub fn look(checks: &[String]) -> Facts {
    let release = read("/etc/os-release");
    let system = release.lines().find_map(|line| line.strip_prefix("PRETTY_NAME=")).unwrap_or_default();
    let memory = read("/proc/meminfo");
    let memory = memory.lines().find_map(|line| line.strip_prefix("MemTotal:")?.trim().strip_suffix("kB"));
    Facts {
        system: system.trim_matches('"').to_owned(),
        kernel: read("/proc/sys/kernel/osrelease").trim().to_owned(),
        host: read("/proc/sys/kernel/hostname").trim().to_owned(),
        efi: Path::new("/sys/firmware/efi").exists(),
        cpus: thread::available_parallelism().map_or(1, |cpus| cpus.get() as u32),
        memory: memory.and_then(|kib| kib.trim().parse::<u64>().ok()).unwrap_or(0) << 10,
        state: output(&["systemctl", "is-system-running"]).trim().to_owned(),
        card: card(),
        no_address: no_address(),
        units: units(&at_boot(), None),
        ports: ports(&owners()),
        mounts: mounts(&read("/proc/self/mounts")),
        fstab: fstab(&read("/etc/fstab")),
        checks: checks.iter().map(|command| check(command)).collect(),
        chain: vec![],
        named: BTreeMap::new(),
        tracks: tracks(),
    }
}

/// How many connections the kernel keeps track of at the most. The files for that are there as soon as something may ask for
/// it, so what tells is whether it has written down any. This server may have none at the moment, so it says something to
/// itself first, to a port where nobody listens.
fn tracks() -> Option<u32> {
    let number = |what: &str| read(format!("/proc/sys/net/netfilter/nf_conntrack_{what}")).trim().parse::<u32>().ok();
    number("count")?;
    let _ = UdpSocket::bind("127.0.0.1:0").and_then(|socket| socket.send_to(b"?", "127.0.0.1:9"));
    number("max").filter(|_| number("count").is_some_and(|count| count > 0))
}

/// The settings that name one of the server's addresses, by address. Reading them all takes a while, so this is not done for
/// a copy, whose start somebody may wait for.
pub fn named(facts: &Facts) -> BTreeMap<String, Vec<String>> {
    let addresses = facts.card.iter().flat_map(|card| &card.addresses);
    let named = addresses.map(|address| {
        let mut found = Vec::new();
        mentions(Path::new("/etc"), address, &mut found);
        (address.clone(), found)
    });
    named.filter(|(_, found)| !found.is_empty()).collect()
}

/// Finds the files that name an address, and in which line.
fn mentions(folder: &Path, address: &str, found: &mut Vec<String>) {
    // The copy gets a network of its own, and the others do not count.
    let skipped = [
        "/etc/touchdown",
        "/etc/netplan",
        "/etc/network",
        "/etc/systemd/network",
        "/etc/ssl",
        "/etc/cloud",
        "/etc/NetworkManager",
    ];
    let mut all: Vec<PathBuf> =
        fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    all.sort();
    for path in all {
        let Ok(is) = fs::symlink_metadata(&path) else {
            continue;
        };
        if skipped.iter().any(|skipped| path == Path::new(skipped)) {
            continue;
        }
        if is.is_dir() {
            mentions(&path, address, found);
        } else if is.is_file() && is.size() < 1 << 20 {
            // What is no text is no setting.
            let text = fs::read_to_string(&path).unwrap_or_default();
            found.extend(settings::names(&text, address).first().map(|line| format!("{}:{line}", path.display())));
        }
    }
}

/// Follows a copy as it starts. `ready` hears of the first moment at which it has all that the old server had. The answer
/// is what it is when it has started as far as it will, and does not change any more.
pub fn follow(expected: &crate::fit::Expected, most: Duration, ready: impl FnOnce(&Facts, f32)) -> Facts {
    let (old, checks) = (&expected.facts, &expected.checks[..]);
    // How long it rests between two looks at all of it, and at the ports.
    let [rest, blink] = if expected.hurry { [20, 2] } else { [100, 20] }.map(Duration::from_millis);
    const PAUSE: Duration = Duration::from_millis(1500);
    /// For how long nothing may change while something is still missing and nothing failed. A program can run for some
    /// seconds before it opens its port, as all that it reads comes from a disk that was never read before.
    const LATE: Duration = Duration::from_secs(10);
    let wanted: BTreeSet<(bool, u16)> = compare::expected(old);
    let began = Instant::now();
    let (mut ready, mut last, mut looked) = (Some(ready), None::<(_, Instant)>, Instant::now());
    let (mut until, mut glanced) = (u64::MAX, None);
    let mut opened = None;
    while began.elapsed() < most {
        // The ports first, as they are the last to come and cost the least to look at, and everything else that is asked
        // now takes time from the start itself.
        let rested = glanced.is_none_or(|glanced: Instant| glanced.elapsed() > rest);
        if ready.is_some() && rested && wanted.is_subset(&open()) {
            let opened = *opened.get_or_insert_with(|| began.elapsed().as_secs_f32());
            let mut now = glance(old);
            if ["starting", "initializing"].contains(&now.state.as_str()) {
                now.state = "far enough".into();
            }
            if compare::passes(&compare::compare(old, &now)) && checks.iter().all(|command| check(command).passed) {
                until = up();
                ready.take().into_iter().for_each(|ready| ready(&now, opened));
            }
            glanced = Some(Instant::now());
        }
        if looked.elapsed() > PAUSE {
            looked = Instant::now();
            let state = output(&["systemctl", "is-system-running"]);
            // A service that ends right after it was started, or is started again and again, takes a moment to show it.
            if !["starting", "initializing", ""].contains(&state.trim()) {
                let now = (state, units(&BTreeSet::new(), None), wanted.intersection(&open()).count());
                let since = last.as_ref().filter(|(before, _)| *before == now).map(|(_, since)| *since);
                let over = ready.is_none() || compare::is_lost(old, now.0.trim(), &now.1);
                if since.is_some_and(|since| over || since.elapsed() > LATE) {
                    break;
                }
                last = Some((now, since.unwrap_or(looked)));
            }
        }
        thread::sleep(if ready.is_some() { blink } else { PAUSE / 10 });
    }
    Facts { chain: waited(old, until), ..look(checks) }
}

/// What tells whether a copy has all that the old server has, and no more, as everyone waits for the answer.
fn glance(old: &Facts) -> Facts {
    const LIST: &[&str] = &[
        "systemctl",
        "list-units",
        "--all",
        "--full",
        "--plain",
        "--no-legend",
        "--type=service,mount,swap,socket,timer",
    ];
    thread::scope(|scope| {
        let state = scope.spawn(|| output(&["systemctl", "is-system-running"]).trim().to_owned());
        let card = scope.spawn(card);
        Facts {
            units: units(&BTreeSet::new(), Some(&that_tell(old, &output(LIST)))),
            ports: ports(&BTreeMap::new()),
            mounts: mounts(&read("/proc/self/mounts")),
            fstab: fstab(&read("/etc/fstab")),
            state: state.join().unwrap_or_default(),
            card: card.join().unwrap_or_default(),
            ..Facts::default()
        }
    })
}

/// Which units say whether a copy has all, of those that systemd lists: what it has to have, what fails, and what runs only
/// here, as that may fail again and again. systemd takes a millisecond to say all about one, and has more to do just then.
fn that_tell(old: &Facts, list: &str) -> BTreeSet<String> {
    let ran = |name: &str| old.units.iter().any(|unit| unit.name == name && unit.state == State::Runs);
    let listed = list.lines().filter_map(|line| {
        // There may be a mark before the name.
        let mut words = line.split_whitespace().skip_while(|word| !word.contains('.'));
        let (name, _, active, sub) = (words.next()?, words.next()?, words.next()?, words.next()?);
        let only_here = name.ends_with(".service") && sub == "running" && !ran(name);
        (active == "failed" || sub == "auto-restart" || only_here).then(|| name.to_owned())
    });
    compare::needed(old).map(|unit| unit.name.clone()).chain(listed).collect()
}

/// For how long the kernel has run, in microseconds.
fn up() -> u64 {
    let seconds = read("/proc/uptime").split_whitespace().next().and_then(|up| up.parse::<f64>().ok());
    seconds.map_or(u64::MAX, |seconds| (seconds * 1e6) as u64)
}

/// What systemd is starting or stopping right now.
pub fn jobs() -> Vec<String> {
    let all = output(&["systemctl", "list-jobs", "--no-legend", "--plain"]);
    let job = |line: &str| {
        let [_, unit, what, "running"] = line.split_whitespace().collect::<Vec<_>>()[..] else { return None };
        Some(format!("{what} {unit}"))
    };
    all.lines().filter_map(job).take(20).collect()
}

/// What this start waited for until all that the old server has was there, which was at `until`.
fn waited(old: &Facts, until: u64) -> Vec<Step> {
    const ASKED: &str = "--property=Id,After,InactiveExitTimestampMonotonic,ActiveEnterTimestampMonotonic,\
                         InactiveEnterTimestampMonotonic";
    let all = chain::read(&output(&["systemctl", "show", ASKED, "*"]));
    let services = compare::needed(old).map(|unit| unit.name.as_str()).filter(|name| name.ends_with(".service"));
    chain::chain(&all, &services.collect::<Vec<_>>(), until)
}

fn check(command: &str) -> Check {
    // `timeout` is there wherever a shell is, and a check that never ends would keep all from being said.
    let ran = Command::new("timeout").args(["60", "/bin/sh", "-c", command]).stdin(Stdio::null()).output();
    let (passed, said) = match ran {
        Ok(ran) => (ran.status.success(), String::from_utf8_lossy(&[ran.stdout, ran.stderr].concat()).into_owned()),
        Err(why) => (false, why.to_string()),
    };
    Check { command: command.to_owned(), passed, said: short(said.trim().lines().last().unwrap_or_default()) }
}

fn short(line: &str) -> String {
    line.trim().chars().take(240).collect()
}

/// Why there is no address, if there is none.
fn no_address() -> String {
    if card().is_some_and(|card| !card.addresses.is_empty()) {
        return String::new();
    }
    let who =
        ["systemd-networkd", "networking", "NetworkManager", "systemd-udevd"].map(|unit| format!("--unit={unit}"));
    let words = ["journalctl", "--boot", "--no-pager", "--output=short-monotonic", "--no-hostname", "--lines=12"];
    let said = output(&words.into_iter().chain(who.iter().map(String::as_str)).collect::<Vec<_>>());
    let cards = output(&["ip", "-br", "address"]);
    let state = output(&["networkctl", "--no-legend", "--no-pager", "list"]);
    let lines = cards.lines().chain(state.lines()).chain(said.lines()).map(short);
    lines.filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" | ")
}

/// The card that the default route goes through.
fn card() -> Option<Card> {
    let routes = read("/proc/net/route");
    let name = routes
        .lines()
        .skip(1)
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .filter(|route| route.len() > 7 && route[1] == "00000000" && route[7] == "00000000")
        .min_by_key(|route| route[6].parse::<u32>().unwrap_or(u32::MAX))
        .map(|route| route[0].to_owned());
    // Without a way out, the first card with an address, as there is one on a network without a way out too.
    let all: Value = serde_json::from_str(&output(&["ip", "-j", "address", "show"])).unwrap_or_default();
    let addresses = |card: &Value| -> Vec<String> {
        let all = card["addr_info"].as_array().into_iter().flatten();
        let fixed = all.filter(|at| at["family"] == "inet" && at["scope"] == "global");
        fixed.filter_map(|at| at["local"].as_str().map(str::to_owned)).collect()
    };
    let real = |name: &str| Path::new("/sys/class/net").join(name).join("device").exists();
    let is_it = |card: &&Value| match (&name, card["ifname"].as_str()) {
        (Some(name), at) => at == Some(name),
        (None, at) => at.is_some_and(real) && !addresses(card).is_empty(),
    };
    let card = all.as_array()?.iter().find(is_it)?;
    let name = card["ifname"].as_str()?;
    Some(Card {
        name: name.to_owned(),
        hardware: card["address"].as_str().unwrap_or_default().to_owned(),
        addresses: addresses(card),
        real: real(name),
    })
}

const FIREWALLS: [&str; 4] = ["firewalld.service", "netfilter-persistent.service", "nftables.service", "ufw.service"];

/// The units that systemd starts by itself.
fn at_boot() -> BTreeSet<String> {
    let all = output(&["systemctl", "list-dependencies", "--plain", "--no-pager", "default.target"]);
    all.lines().map(|line| line.trim().to_owned()).collect()
}

/// What runs or fails, of all units or only of these.
fn units(at_boot: &BTreeSet<String>, only: Option<&BTreeSet<String>>) -> Vec<Unit> {
    const ASKED: &str =
        "--property=Id,Type,ActiveState,SubState,UnitFileState,TriggeredBy,NRestarts,Result,FragmentPath";
    // A name may begin with a dash.
    let mut words = vec!["systemctl", "show", ASKED, "--"];
    match only {
        // Without a name it would tell of itself.
        Some(only) if only.is_empty() => return Vec::new(),
        Some(only) => words.extend(only.iter().map(String::as_str)),
        None => words.extend(["*.service", "*.mount", "*.swap", "*.socket", "*.timer"]),
    }
    let all = output(&words);
    let mut units = Vec::new();
    for unit in all.split("\n\n") {
        let unit: BTreeMap<&str, &str> = unit.lines().filter_map(|line| line.split_once('=')).collect();
        let is = |name: &str| unit.get(name).copied().unwrap_or_default();
        let name = is("Id");
        let service = name.ends_with(".service");
        let restarts = is("NRestarts").parse().unwrap_or(0) > 0;
        let state = match (is("ActiveState"), is("SubState")) {
            ("failed", _) | ("activating", "auto-restart") => State::Failed,
            // It runs for now, but not for long.
            ("active", "running") if restarts && !matches!(is("Result"), "" | "success") => State::Failed,
            ("active", "running") if service => State::Runs,
            // It did its one thing, and stays done. Of those that come with the system only the firewalls count, as others
            // are about the hardware and differ.
            ("active", "exited")
                if service && (is("FragmentPath").starts_with("/etc/") || FIREWALLS.contains(&name)) =>
            {
                State::Runs
            }
            ("active", _) if name.ends_with(".timer") => State::Runs,
            _ => State::Other,
        };
        if state == State::Other {
            continue;
        }
        units.push(Unit {
            name: name.to_owned(),
            state,
            once: is("Type") == "oneshot" && is("SubState") != "exited",
            started: match is("UnitFileState") {
                _ if at_boot.contains(name) => Started::Boot,
                "disabled" | "transient" if is("TriggeredBy").is_empty() && is("Type") != "dbus" => Started::Hand,
                _ => Started::Need,
            },
            why: if state == State::Failed { why(name) } else { String::new() },
        });
    }
    units
}

/// The most telling of the last lines that a unit wrote.
fn why(unit: &str) -> String {
    let own = format!("_SYSTEMD_UNIT={unit}");
    let own = output(&["journalctl", "--boot", "--no-pager", "--output=cat", "--lines=12", &own]);
    let about = output(&["journalctl", "--boot", "--no-pager", "--output=cat", "--lines=6", "--unit", unit]);
    let telling = |line: &&str| {
        let line = line.to_lowercase();
        ["error", "fail", "cannot", "can't", "could not", "denied", "refused", "not found", "no such", "emerg", "fatal"]
            .iter()
            .any(|word| line.contains(word))
    };
    let last = |text: &str| {
        let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
        lines.iter().rfind(|line| telling(line)).or(lines.last()).map(|line| short(line))
    };
    last(&own).or_else(|| last(&about)).unwrap_or_default()
}

/// The ports that something waits on, and whether they are UDP's.
fn open() -> BTreeSet<(bool, u16)> {
    ports(&BTreeMap::new()).iter().map(|port| (port.udp, port.port)).collect()
}

fn ports(owners: &BTreeMap<String, (String, String)>) -> Vec<Port> {
    let mut ports = Vec::new();
    for (table, udp) in [("tcp", false), ("tcp6", false), ("udp", true), ("udp6", true)] {
        for line in read(format!("/proc/net/{table}")).lines().skip(1) {
            let words: Vec<&str> = line.split_whitespace().collect();
            // 0A is listening. A UDP port that waits for anyone has no other side.
            let waits = |state: &str, other: &str| if udp { other.ends_with(":0000") } else { state == "0A" };
            let [_, own, other, state, _, _, _, _, _, inode, ..] = words[..] else {
                continue;
            };
            let Some((address, port)) = own.split_once(':').filter(|_| waits(state, other)) else {
                continue;
            };
            let (program, unit) = owners.get(inode).cloned().unwrap_or_default();
            ports.push(Port {
                udp,
                address: address_of(address),
                port: u16::from_str_radix(port, 16).unwrap_or(0),
                program,
                unit,
            });
        }
    }
    ports.sort_by(|a, b| (a.udp, a.port, &a.address).cmp(&(b.udp, b.port, &b.address)));
    ports.dedup();
    ports
}

/// The kernel writes each four bytes of an address as a number of this machine.
fn address_of(hex: &str) -> String {
    let words: Vec<[u8; 4]> = (0..hex.len() / 8)
        .filter_map(|at| u32::from_str_radix(&hex[8 * at..8 * at + 8], 16).ok().map(u32::to_ne_bytes))
        .collect();
    match <[u8; 16]>::try_from(words.concat()) {
        Ok(bytes) => Ipv6Addr::from(bytes).to_string(),
        Err(_) => words.first().map_or_else(String::new, |bytes| Ipv4Addr::from(*bytes).to_string()),
    }
}

/// The program and the unit of systemd of each open socket, by its number.
fn owners() -> BTreeMap<String, (String, String)> {
    let mut owners = BTreeMap::new();
    for process in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let at = process.path();
        if !process.file_name().as_encoded_bytes().iter().all(u8::is_ascii_digit) {
            continue;
        }
        let mut who = None;
        for file in fs::read_dir(at.join("fd")).into_iter().flatten().flatten() {
            let to = fs::read_link(file.path()).unwrap_or_default();
            let Some(inode) = to.to_str().and_then(|to| to.strip_prefix("socket:[")?.strip_suffix(']')) else {
                continue;
            };
            let who = who.get_or_insert_with(|| {
                let group = read(at.join("cgroup"));
                let group = group
                    .lines()
                    .find_map(|line| line.strip_prefix("0::").or(line.split_once("name=systemd:").map(|(_, at)| at)));
                let mut parts = group.unwrap_or_default().split('/');
                let unit = parts
                    .find(|part| part.ends_with(".scope") || part.ends_with(".service") && !part.starts_with("user@"));
                (read(at.join("comm")).trim().to_owned(), unit.unwrap_or_default().to_owned())
            });
            // systemd holds the sockets of what it starts, and what it started says more.
            if who.0 != "systemd" || !owners.contains_key(inode) {
                owners.insert(inode.to_owned(), who.clone());
            }
        }
    }
    owners
}

fn mounts(table: &str) -> Vec<Mount> {
    let passing = ["/run/", "/snap/", "/var/snap/", "/var/lib/docker/", "/var/lib/containers/", "/proc/", "/sys/"];
    let mut mounts: Vec<Mount> = Vec::new();
    for line in table.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let [what, at, kind, ..] = words[..] else {
            continue;
        };
        let on_a_disk = what.starts_with("/dev/") && !what.starts_with("/dev/loop");
        let on_the_network = what.contains(":/") || what.starts_with("//");
        if !on_a_disk && !on_the_network || passing.iter().any(|part| at.starts_with(part)) {
            continue;
        }
        let what = if on_a_disk { device(what) } else { what.to_owned() };
        mounts.push(Mount { at: at.replace("\\040", " "), kind: kind.to_owned(), what });
    }
    mounts
}

/// The kernel's name of a device, such as `sda1`, or nothing when there is none.
fn device(what: &str) -> String {
    let path = match what.split_once('=') {
        Some((kind, name)) => format!("/dev/disk/by-{}/{}", kind.to_lowercase(), name.trim_matches('"')),
        None => what.to_owned(),
    };
    let real = fs::canonicalize(path).ok();
    real.and_then(|real| Some(real.strip_prefix("/dev").ok()?.to_str()?.to_owned())).unwrap_or_default()
}

fn fstab(text: &str) -> Vec<Wanted> {
    let mut all = Vec::new();
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if let [what, at, kind, options, ..] = words[..]
            && !what.starts_with('#')
            && (what.starts_with("/dev/") || what.contains('='))
            && kind != "swap"
            && !options.split(',').any(|option| option == "noauto")
        {
            all.push(Wanted { what: what.replace('"', ""), at: at.to_owned(), device: device(what) });
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_tells_something_is_asked_about() {
        let unit = |name: &str, state, once| Unit { name: name.into(), state, once, ..Unit::default() };
        let old = Facts {
            units: vec![
                unit("nginx.service", State::Runs, false),
                unit("apt-daily.service", State::Runs, true),
                unit("old.service", State::Failed, false),
            ],
            ..Facts::default()
        };
        let list = "nginx.service loaded active running A server\n\
                    apt-daily.service loaded active running Updates\n\
                    cron.service loaded inactive dead Jobs\n\
                    data.mount loaded active mounted /data\n\
                    \u{25cf} disk.mount loaded failed failed /disk\n\
                    more.service loaded active running Not on the old server\n\
                    worker.service loaded activating auto-restart A worker\n";
        let asked = that_tell(&old, list);
        assert_eq!(
            asked.into_iter().collect::<Vec<_>>(),
            ["disk.mount", "more.service", "nginx.service", "worker.service"]
        );
    }

    /// Of the system that this runs on, if systemd runs there.
    #[test]
    fn so_the_answer_is_the_same_as_of_all() {
        let all = units(&BTreeSet::new(), None);
        let of = |units: Vec<Unit>| -> Vec<(String, bool)> {
            units.into_iter().map(|unit| (unit.name, unit.state == State::Failed)).collect()
        };
        for left_out in 0..=all.len().min(3) {
            let old = Facts { units: all.iter().skip(left_out).cloned().collect(), ..Facts::default() };
            let (few, all) = (glance(&old), Facts { units: units(&BTreeSet::new(), None), ..glance(&old) });
            let found = |new: &Facts| -> Vec<String> {
                compare::compare(&old, new).into_iter().map(|finding| finding.what).collect()
            };
            assert_eq!(found(&few), found(&all));
            assert!(of(few.units).len() <= of(all.units).len());
        }
    }

    #[test]
    fn addresses_are_read_as_the_kernel_writes_them() {
        assert_eq!(address_of("0100007F"), "127.0.0.1");
        assert_eq!(address_of("00000000000000000000000001000000"), "::1");
    }

    #[test]
    fn only_disks_and_shares_are_told_as_mounted() {
        let table = "/dev/none /  ext4 rw 0 0\ntmpfs /run tmpfs rw 0 0\n/dev/loop3 /snap/core/1 squashfs ro 0 0\n\
                     nas:/export /nas nfs4 rw 0 0\noverlay /var/lib/docker/x overlay rw 0 0\n";
        let at: Vec<String> = mounts(table).into_iter().map(|mount| mount.at).collect();
        assert_eq!(at, ["/", "/nas"]);
    }

    /// Whatever server this is, it has a kernel and this program's own socket.
    #[cfg(target_os = "linux")]
    #[test]
    fn this_machine_can_be_looked_at() {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let facts = look(&["echo no; exit 3".into()]);
        assert!(!facts.kernel.is_empty() && facts.memory > 0);
        let own = facts.ports.iter().find(|port| port.port == socket.local_addr().unwrap().port()).unwrap();
        assert_eq!((own.address.as_str(), own.udp), ("127.0.0.1", false));
        assert!(!own.program.is_empty());
        assert_eq!(facts.checks, [Check { command: "echo no; exit 3".into(), passed: false, said: "no".into() }]);
    }
}

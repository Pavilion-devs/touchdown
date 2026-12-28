//! What a copy lacks of the server it was made of.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::facts::{Facts, Port, Started, State, Unit};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// Whether the copy cannot take the server's place like this.
    pub bad: bool,
    pub what: String,
}

/// Services of the place where the server is now. They have nothing to do anywhere else.
pub const OF_THE_OLD_HOST: [&str; 19] = [
    "amazon-ssm-agent.service",
    "cloud-config.service",
    "cloud-final.service",
    "cloud-init-local.service",
    "cloud-init-main.service",
    "cloud-init-network.service",
    "cloud-init.service",
    "do-agent.service",
    "droplet-agent.service",
    "google-guest-agent-manager.service",
    "google-guest-agent.service",
    "google-osconfig-agent.service",
    "google-shutdown-scripts.service",
    "google-startup-scripts.service",
    "hv-kvp-daemon.service",
    "open-vm-tools.service",
    "qemu-guest-agent.service",
    "snap.amazon-ssm-agent.amazon-ssm-agent.service",
    "walinuxagent.service",
];

/// Whether a unit comes and goes with who is logged in, or is ours.
fn passes_by(unit: &str) -> bool {
    ["user@", "user-runtime-dir@", "getty@", "serial-getty@", "ifup@", "touchdown-"]
        .iter()
        .any(|name| unit.starts_with(name))
        || OF_THE_OLD_HOST.contains(&unit)
}

/// The one that WireGuard is given everywhere, though it is among those that are picked by chance.
const WIREGUARD: u16 = 51820;

/// Whether it is chance on which port it is, as it was not asked for.
fn by_chance(port: &Port) -> bool {
    port.port >= 32768 && !(port.udp && port.port == WIREGUARD)
        || port.udp && [68, 546].contains(&port.port)
        // A tunnel of someone who is logged in.
        || port.program.starts_with("sshd") && port.unit.ends_with(".scope")
}

/// The ports, and whether they are UDP's, without which a copy lacks something.
pub fn expected(old: &Facts) -> BTreeSet<(bool, u16)> {
    let ports = old.ports.iter().filter(|port| !by_chance(port) && !passes_by(&port.unit));
    ports.map(|port| (port.udp, port.port)).collect()
}

/// The units that a copy has to have running.
pub fn needed(old: &Facts) -> impl Iterator<Item = &Unit> {
    old.units.iter().filter(|unit| unit.state == State::Runs && !unit.once && !passes_by(&unit.name))
}

/// Whether no more waiting makes this copy what the old server is: it stopped in the middle, or something fails that did not.
pub fn is_lost(old: &Facts, state: &str, units: &[Unit]) -> bool {
    let fails = |units: &[Unit], name: &str| units.iter().any(|unit| unit.name == name && unit.state == State::Failed);
    let new = |unit: &&Unit| !passes_by(&unit.name) && !fails(&old.units, &unit.name);
    state == "maintenance" || units.iter().filter(new).any(|unit| unit.state == State::Failed)
}

/// Bad things first, and the ones that explain others before those.
pub fn compare(old: &Facts, new: &Facts) -> Vec<Finding> {
    let mut found = Vec::new();
    let mut say = |bad: bool, what: String| found.push(Finding { bad, what });

    let gone: Vec<String> = new
        .fstab
        .iter()
        .filter(|wanted| wanted.device.is_empty() && new.mounts.iter().all(|mount| mount.at != wanted.at))
        .map(|wanted| format!("{} wants the disk {}, which is not here", wanted.at, wanted.what))
        .collect();
    let stuck = ["maintenance", "starting", "initializing", "offline"].contains(&new.state.as_str());
    if stuck {
        let why = if gone.is_empty() { "it said no more".to_owned() } else { gone.join("; ") };
        let how = if new.state == "maintenance" { "stops in emergency mode" } else { "does not finish" };
        say(true, format!("the start {how}: {why}"));
    }
    let why = |why: &str| if why.is_empty() { String::new() } else { format!(": {why}") };
    match &new.card {
        Some(card) if !card.addresses.is_empty() => {}
        _ => say(true, format!("it has no address on the network{}", why(&new.no_address))),
    }

    let mut told: Vec<&str> = Vec::new();
    for unit in needed(old) {
        let there = new.units.iter().find(|there| there.name == unit.name);
        if there.is_some_and(|there| there.state == State::Runs) || stuck {
            continue;
        }
        let said = there.map(|there| why(&there.why)).unwrap_or_default();
        match unit.started {
            _ if there.is_some_and(|there| there.state == State::Failed) => {
                say(true, format!("{} fails{said}", unit.name));
            }
            Started::Boot => say(true, format!("{} does not run{said}", unit.name)),
            Started::Hand => {
                say(
                    true,
                    format!(
                        "{0} was started by hand on the old server, and nothing starts it when the server \
                                   starts: `systemctl enable {0}` there",
                        unit.name
                    ),
                );
            }
            Started::Need => continue,
        }
        told.push(&unit.name);
    }
    for unit in new.units.iter().filter(|unit| unit.state == State::Failed && !passes_by(&unit.name)) {
        let before = old.units.iter().find(|before| before.name == unit.name);
        if told.contains(&unit.name.as_str()) || stuck {
            continue;
        }
        if before.is_some_and(|before| before.state == State::Failed) {
            say(false, format!("{} fails, as it does on the old server", unit.name));
        } else {
            say(true, format!("{} fails{}", unit.name, why(&unit.why)));
        }
        told.push(&unit.name);
    }

    for port in old.ports.iter().filter(|port| !by_chance(port)) {
        let kind = if port.udp { "UDP port" } else { "port" };
        let there = new.ports.iter().any(|there| (there.udp, there.port) == (port.udp, port.port));
        // The same port of IPv6, or of another address.
        let again = old
            .ports
            .iter()
            .take_while(|other| *other != port)
            .any(|other| (other.udp, other.port) == (port.udp, port.port));
        if there && !port.udp && outside(&port.address) && !again {
            let mut now = new.ports.iter().filter(|there| !there.udp && there.port == port.port);
            if now.all(|there| !outside(&there.address)) {
                say(true, format!("port {} answers only the copy itself, and on the old server others too", port.port));
            }
        }
        if there || again || stuck || told.contains(&port.unit.as_str()) || passes_by(&port.unit) {
            continue;
        }
        if port.program.is_empty() {
            say(
                true,
                format!(
                    "nothing answers on {kind} {}, which the old server's kernel holds itself, as for a tunnel; \
                               was that set up by hand?",
                    port.port
                ),
            );
        } else if port.unit.ends_with(".scope") && !port.unit.starts_with("docker-") || port.unit.is_empty() {
            say(
                true,
                format!(
                    "nothing answers on {kind} {}: {} was started by hand on the old server, and nothing \
                               starts it when the server starts",
                    port.port, port.program
                ),
            );
        } else {
            say(true, format!("nothing answers on {kind} {}, where the old server has {}", port.port, port.program));
        }
    }

    for mount in &old.mounts {
        if new.mounts.iter().any(|there| there.at == mount.at) || stuck {
            continue;
        }
        if mount.what.contains(":/") || mount.what.starts_with("//") {
            say(
                false,
                format!("{} is not there: {} is on the network, which a rehearsal cannot reach", mount.at, mount.what),
            );
        } else {
            say(
                true,
                format!("{} is not there: on the old server it is {}, and only one disk moves", mount.at, mount.what),
            );
        }
    }
    for check in new.checks.iter().filter(|check| !check.passed) {
        say(true, format!("`{}` fails{}", check.command, why(&check.said)));
    }
    found.sort_by_key(|finding| !finding.bad);
    found
}

/// Why the server cannot be fitted at all, which is better known before its disk is copied.
pub fn cannot(old: &Facts) -> Option<String> {
    let root = old.mounts.iter().find(|mount| mount.at == "/")?;
    (root.kind != "ext4")
        .then(|| format!("its system is on {}, which cannot be prepared for Virtax yet: only ext4 can", root.kind))
}

/// Whether an address is one that others can use too.
fn outside(address: &str) -> bool {
    !address.starts_with("127.") && address != "::1"
}

/// The ports that the old server has for others, and the copy has too.
pub fn outward(old: &Facts, new: &Facts) -> Vec<u16> {
    let mine = |facts: &Facts| -> BTreeSet<u16> {
        let ports = facts.ports.iter().filter(|port| !port.udp && !by_chance(port) && outside(&port.address));
        ports.map(|port| port.port).collect()
    };
    mine(old).intersection(&mine(new)).copied().collect()
}

/// What to say of those ports, of which only `answer` answered another machine.
pub fn unreached(old: &Facts, new: &Facts, answer: &[u16]) -> Vec<Finding> {
    let own = new.card.as_ref().map(|card| card.addresses.clone()).unwrap_or_default();
    let mut found = Vec::new();
    for port in outward(old, new).into_iter().filter(|port| !answer.contains(port)) {
        let waits = new.ports.iter().filter(|other| !other.udp && other.port == port);
        let addresses: Vec<&str> = waits.map(|other| other.address.as_str()).collect();
        let open = addresses.iter().any(|at| ["0.0.0.0", "::"].contains(at) || own.iter().any(|own| own == at));
        found.push(if open {
            let what = format!("port {port} does not answer others in the copy: a firewall there may keep them out");
            Finding { bad: false, what }
        } else {
            let at = addresses.join(" and ");
            Finding { bad: true, what: format!("port {port} waits on {at} only, where nobody from outside gets") }
        });
    }
    found
}

pub fn passes(found: &[Finding]) -> bool {
    found.iter().all(|finding| !finding.bad)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::{Card, Check, Mount, Wanted};

    fn unit(name: &str, state: State, started: Started) -> Unit {
        Unit { name: name.into(), state, started, ..Unit::default() }
    }

    fn port(port: u16, program: &str, unit: &str) -> Port {
        Port { address: "0.0.0.0".into(), port, program: program.into(), unit: unit.into(), udp: false }
    }

    fn server() -> Facts {
        Facts {
            state: "running".into(),
            card: Some(Card { name: "ens3".into(), addresses: vec!["192.0.2.10".into()], ..Card::default() }),
            units: vec![
                unit("nginx.service", State::Runs, Started::Boot),
                unit("worker.service", State::Runs, Started::Hand),
                unit("systemd-hostnamed.service", State::Runs, Started::Need),
                unit("user@0.service", State::Runs, Started::Need),
                unit("google-guest-agent.service", State::Runs, Started::Boot),
                Unit { once: true, ..unit("apt-daily.service", State::Runs, Started::Boot) },
                unit("old.service", State::Failed, Started::Boot),
            ],
            ports: vec![
                port(80, "nginx", "nginx.service"),
                port(22, "sshd", "ssh.service"),
                port(41234, "x", "x.service"),
            ],
            mounts: vec![Mount { at: "/".into(), kind: "ext4".into(), what: "sda1".into() }],
            ..Facts::default()
        }
    }

    fn bad(old: &Facts, new: &Facts) -> Vec<String> {
        compare(old, new).into_iter().filter(|finding| finding.bad).map(|finding| finding.what).collect()
    }

    #[test]
    fn a_copy_with_all_that_the_server_has_passes() {
        let old = server();
        let mut new = old.clone();
        // What comes and goes, or stays behind, is not missed.
        new.units.retain(|unit| ["nginx.service", "worker.service", "old.service"].contains(&unit.name.as_str()));
        new.ports.pop();
        let found = compare(&old, &new);
        assert!(passes(&found), "{found:?}");
        assert_eq!(found.len(), 1, "what fails on both is told: {found:?}");
    }

    #[test]
    fn waiting_ends_when_something_fails_that_did_not() {
        let old = server();
        let mut units = old.units.clone();
        units.remove(0);
        assert!(!is_lost(&old, "running", &units), "one that is not there yet may come, and one failed before");
        assert!(is_lost(&old, "maintenance", &units));
        units.push(unit("google-guest-agent.service", State::Failed, Started::Boot));
        assert!(!is_lost(&old, "degraded", &units), "nobody misses that one");
        units.push(unit("data.mount", State::Failed, Started::Boot));
        assert!(is_lost(&old, "degraded", &units));
    }

    #[test]
    fn what_is_missing_is_told_once_and_with_the_reason() {
        let old = server();
        let mut new = old.clone();
        new.units[0] = Unit {
            why: "bind() to 192.0.2.10:80 failed".into(),
            ..unit("nginx.service", State::Failed, Started::Boot)
        };
        new.units.remove(1);
        new.ports.remove(0);
        let found = bad(&old, &new);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].contains("nginx.service fails: bind()"), "{found:?}");
        assert!(found[1].contains("systemctl enable worker.service"), "{found:?}");
    }

    #[test]
    fn a_program_started_by_hand_is_told_from_a_service() {
        let mut old = server();
        old.ports.push(port(3000, "node", "session-3.scope"));
        old.ports.push(Port { address: "::".into(), ..port(3000, "node", "session-3.scope") });
        old.ports.push(port(6010, "sshd", "session-4.scope"));
        old.ports.push(port(8080, "docker-proxy", "docker.service"));
        let found = bad(&old, &server());
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].contains("3000") && found[0].contains("by hand"), "{found:?}");
        assert!(found[1].contains("8080") && !found[1].contains("by hand"), "{found:?}");
    }

    #[test]
    fn a_port_that_no_program_holds_is_the_kernels() {
        let mut old = server();
        old.ports.push(Port { udp: true, ..port(51820, "", "") });
        let found = bad(&old, &server());
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("UDP port 51820, which the old server's kernel holds"), "{found:?}");
    }

    #[test]
    fn a_start_that_gets_stuck_is_told_by_its_cause_alone() {
        let old = server();
        let wanted = Wanted { what: "UUID=dead".into(), at: "/data".into(), device: String::new() };
        let new =
            Facts { state: "maintenance".into(), fstab: vec![wanted], card: old.card.clone(), ..Facts::default() };
        assert_eq!(
            bad(&old, &new),
            ["the start stops in emergency mode: /data wants the disk UUID=dead, which is not here"]
        );
    }

    #[test]
    fn a_system_that_cannot_be_fitted_is_told_beforehand() {
        let mut old = server();
        old.mounts = vec![Mount { at: "/".into(), kind: "ext4".into(), what: "/dev/sda1".into() }];
        assert_eq!(cannot(&old), None);
        old.mounts[0].kind = "xfs".into();
        assert!(cannot(&old).unwrap().contains("on xfs"));
    }

    #[test]
    fn a_port_that_others_cannot_reach_is_told() {
        let mut old = server();
        old.ports.push(Port { address: "127.0.0.1".into(), ..port(5432, "postgres", "postgresql.service") });
        old.ports.push(Port { address: "192.0.2.10".into(), ..port(8080, "shop", "shop.service") });
        assert_eq!(outward(&old, &old), [22, 80, 8080]);
        let mut new = old.clone();
        new.card = Some(Card { addresses: vec!["10.64.0.7".into()], ..Card::default() });
        assert_eq!(unreached(&old, &new, &[22, 80, 8080]), []);
        new.ports[0].address = "127.0.0.1".into();
        assert_eq!(bad(&old, &new), ["port 80 answers only the copy itself, and on the old server others too"]);
        new.ports[0].address = "0.0.0.0".into();
        let found = unreached(&old, &new, &[22]);
        assert_eq!(found.iter().map(|finding| finding.bad).collect::<Vec<_>>(), [false, true], "{found:?}");
        assert!(found[1].what.contains("192.0.2.10"), "{found:?}");
    }

    #[test]
    fn disks_addresses_and_checks_are_looked_at() {
        let mut old = server();
        old.mounts.push(Mount { at: "/data".into(), kind: "ext4".into(), what: "sdb1".into() });
        old.mounts.push(Mount { at: "/nas".into(), kind: "nfs4".into(), what: "nas:/export".into() });
        let mut new = server();
        new.card = None;
        new.checks = vec![Check { command: "curl -f localhost".into(), passed: false, said: "404".into() }];
        let found = bad(&old, &new);
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(found[0].contains("no address") && found[1].contains("sdb1") && found[2].contains("404"), "{found:?}");
    }
}

//! Changes to a server's settings, as text in and text out.
//!
//! Each answers what it changed in words for the user, and the text as it was when there was nothing to change.

use std::net::Ipv4Addr;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use yaml_rust2::yaml::Hash;
use yaml_rust2::{Yaml, YamlEmitter, YamlLoader};

/// Where a device of `/etc/fstab` is, as seen from the copy.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// On the disk that was copied, and found by the name it has there.
    Here,
    /// On the disk that was copied, but found only by this name from now on.
    Renamed(String),
    /// Not on the disk that was copied.
    Gone,
}

/// What a missing disk is waited for: hardly at all, and never so that the start fails.
const OPTIONAL: &str = "nofail,x-systemd.device-timeout=1s";

/// Lets the server start without the disks that did not come along.
pub fn fstab(text: &str, place: impl Fn(&str) -> Place) -> (String, Vec<String>) {
    let mut changes = Vec::new();
    let lines = text.split_inclusive('\n').map(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let [what, at, _, options, ..] = words[..] else {
            return line.to_owned();
        };
        let named = ["UUID=", "LABEL=", "PARTUUID=", "PARTLABEL=", "/dev/"].iter().any(|name| what.starts_with(name));
        if what.starts_with('#') || !named {
            return line.to_owned();
        }
        match place(&what.replace('"', "")) {
            Place::Here => line.to_owned(),
            Place::Renamed(name) => {
                changes.push(format!("{at} is found as {name}, as {what} is a name that this disk no longer has"));
                line.replacen(what, &name, 1)
            }
            Place::Gone if options.split(',').any(|option| option == "nofail" || option == "noauto") => line.to_owned(),
            Place::Gone => {
                changes.push(format!("{at} is no longer needed to start, as {what} is a disk that is not here"));
                // Only the fourth word, as the third may read the same.
                let options_at = words[3].as_ptr() as usize - line.as_ptr() as usize;
                format!("{}{options},{OPTIONAL}{}", &line[..options_at], &line[options_at + options.len()..])
            }
        }
    });
    let lines = lines.collect();
    (lines, changes)
}

/// Has netplan ask for an address on the card `card`, and leaves its other settings. None when the text says nothing
/// about that card.
pub fn netplan(text: &str, card: &str, hardware: &str) -> Result<Option<String>> {
    let mut all = YamlLoader::load_from_str(text).context("netplan's settings")?;
    let before = all.clone();
    let Some(Yaml::Hash(top)) = all.first_mut() else {
        return Ok(None);
    };
    let Some(Yaml::Hash(network)) = top.get_mut(&key("network")) else {
        return Ok(None);
    };
    let Some(Yaml::Hash(cards)) = network.get_mut(&key("ethernets")) else {
        return Ok(None);
    };
    let is_it = |id: &str, set: &Hash| {
        let text = |set: &Hash, name: &str| set.get(&key(name)).and_then(Yaml::as_str).unwrap_or_default().to_owned();
        match set.get(&key("match")) {
            Some(Yaml::Hash(by)) => {
                let (mac, name) = (text(by, "macaddress"), text(by, "name"));
                text(set, "set-name") == card
                    || !mac.is_empty() && mac.eq_ignore_ascii_case(hardware)
                    || mac.is_empty() && !name.is_empty() && fits(&name, card)
            }
            _ => id == card,
        }
    };
    let mut found = false;
    for (id, set) in cards.iter_mut() {
        let id = id.as_str().context("a card without a name in netplan's settings")?.to_owned();
        if matches!(set, Yaml::Null) {
            *set = Yaml::Hash(Hash::new());
        }
        let Yaml::Hash(set) = set else {
            continue;
        };
        if is_it(&id, set) {
            found = true;
            // The rest goes with the old address, or names the old card.
            for old in [
                "match",
                "set-name",
                "macaddress",
                "addresses",
                "gateway4",
                "gateway6",
                "routes",
                "routing-policy",
                "dhcp6",
                "dhcp4-overrides",
            ] {
                set.remove(&key(old));
            }
            if let Some(Yaml::Hash(names)) = set.get_mut(&key("nameservers")) {
                names.remove(&key("addresses"));
                if names.is_empty() {
                    set.remove(&key("nameservers"));
                }
            }
            if id != card {
                let by = Hash::from_iter([(key("name"), key(card))]);
                set.insert(key("match"), Yaml::Hash(by));
            }
            set.insert(key("dhcp4"), Yaml::Boolean(true));
        } else {
            // It stayed behind, so the start does not wait for it.
            set.insert(key("optional"), Yaml::Boolean(true));
        }
    }
    if !found {
        return Ok(None);
    }
    if all == before {
        return Ok(Some(text.to_owned()));
    }
    let mut out = String::new();
    YamlEmitter::new(&mut out).dump(&all[0]).context("writing netplan's settings")?;
    Ok(Some(out + "\n"))
}

fn key(name: &str) -> Yaml {
    Yaml::String(name.to_owned())
}

/// Whether a pattern with `*` in it, as netplan and systemd take them, fits a name.
fn fits(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((start, rest)) => {
            name.strip_prefix(start).is_some_and(|name| (0..=name.len()).any(|skip| fits(rest, &name[skip..])))
        }
    }
}

/// Has `ifup` ask for an address on the card, in the text of `/etc/network/interfaces` or a file beside it. None when
/// that says nothing about the card.
pub fn interfaces(text: &str, card: &str) -> Option<String> {
    #[derive(PartialEq)]
    enum In {
        Other,
        Kept,
        Dropped,
    }
    const FIXED: [&str; 10] = [
        "address",
        "netmask",
        "broadcast",
        "network",
        "gateway",
        "pointopoint",
        "metric",
        "hwaddress",
        "dns-nameservers",
        "dns-nameserver",
    ];
    let (mut inside, mut found) = (In::Other, false);
    let mut out = String::new();
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let starts = |word: &str| ["iface", "auto", "mapping", "source", "source-directory"].contains(&word);
        let mut keep = match words[..] {
            ["iface", name, "inet", "static" | "dhcp", ..] if name == card && !found => {
                (inside, found) = (In::Kept, true);
                out += &format!("iface {card} inet dhcp\n");
                continue;
            }
            // More addresses of the same card, or one of the next kind.
            ["iface", name, ..] if name == card || name.split(':').next() == Some(card) => {
                inside = In::Dropped;
                false
            }
            ["auto" | "allow-hotplug", name] if name != card && name.split(':').next() == Some(card) => {
                inside = In::Other;
                false
            }
            [word, ..] if starts(word) || word.starts_with("allow-") => {
                inside = In::Other;
                true
            }
            [word, ..] => match inside {
                In::Other => true,
                In::Kept => {
                    // As providers have it that give an address without a network around it.
                    let way = line.contains("route") || line.contains("ip addr") || line.contains("ip -");
                    let command = ["up", "pre-up", "post-up", "down", "pre-down", "post-down"].contains(&word);
                    !FIXED.contains(&word) && !(command && way)
                }
                In::Dropped => false,
            },
            [] => true,
        };
        keep |= words.first().is_some_and(|word| word.starts_with('#'));
        out += &format!("{}{line}\n", if keep { "" } else { "# touchdown: " });
    }
    found.then_some(out)
}

/// Has a kernel command line name the root by what the disk still has, in a boot menu that names it by its place.
pub fn menu(text: &str, place: impl Fn(&str) -> Place) -> (String, Vec<String>) {
    let mut changes = Vec::new();
    let mut out = text.to_owned();
    for word in text.split_whitespace().filter_map(|word| word.strip_prefix("root=/dev/")) {
        if let Place::Renamed(name) = place(&format!("/dev/{word}")) {
            let (old, new) = (format!("root=/dev/{word}"), format!("root={name}"));
            if out.contains(&old) {
                changes.push(format!("the boot menu finds the root as {name}, and no longer as /dev/{word}"));
            }
            out = out.replace(&old, &new);
        }
    }
    (out, changes)
}

/// Where a text names an address, by line. Not where it is only part of a longer one.
pub fn names(text: &str, address: &str) -> Vec<usize> {
    let part = |c: char| c.is_ascii_digit() || c == '.';
    let named = |line: &str| {
        line.match_indices(address).any(|(at, _)| {
            let after = &line[at + address.len()..];
            // A dot after it may end a sentence.
            let goes_on = after.starts_with(|c: char| c.is_ascii_digit())
                || after.strip_prefix('.').is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
            !line[..at].ends_with(part) && !goes_on
        })
    };
    let lines = text.lines().enumerate();
    lines.filter(|(_, line)| !line.trim_start().starts_with(['#', ';']) && named(line)).map(|(at, _)| at + 1).collect()
}

/// The rules by which what comes to the new address reaches programs that wait on the old one only.
pub fn redirect(card: &str, old: &str, ports: &[u16], nft: bool) -> Result<String> {
    ensure!(!ports.is_empty(), "no ports");
    let list: Vec<String> = ports.iter().map(u16::to_string).collect();
    Ok(if nft {
        format!(
            "table ip touchdown {{\n  chain prerouting {{\n    type nat hook prerouting priority -100;\n    \
             iifname \"{card}\" tcp dport {{ {} }} dnat to {old}\n  }}\n}}\n",
            list.join(", ")
        )
    } else {
        let rule = |port| {
            format!("iptables -t nat -A PREROUTING -i {card} -p tcp --dport {port} -j DNAT --to-destination {old}\n")
        };
        list.iter().map(rule).collect()
    })
}

/// On what came by the tunnel from the old server: one bit that hardly anyone else uses, and the same one as what to look
/// at.
pub const MARK: &str = "0x20000000/0x20000000";

/// The rules that mark connections which came by the tunnel, and what answers them. They also tell both sides of a
/// connection how long a packet may be that fits into the tunnel, as a container does not know.
///
/// And they let the tunnel itself in. Its packets come from the old server, whose address is one of this server's own, and
/// Linux takes such packets for forged, and would send the answers to itself. So on this server the old one goes by an
/// address that nobody has, from before anything looks at a packet that came until after everything looked at one that goes.
/// `iptables` cannot do that.
pub fn way_back(tunnel: &str, port: u16, old: &[Ipv4Addr], nft: bool) -> String {
    let (bit, _) = MARK.split_once('/').unwrap_or_default();
    if nft {
        let answers = format!("ct direction reply ct mark and {bit} == {bit} meta mark set meta mark or {bit}");
        let table = "table ip touchdown_way";
        // From the few that are set apart for no one's use.
        let named = || old.iter().zip(8..).map(|(old, last)| (old, format!("192.0.0.{last}")));
        let comes = named().map(|(old, name)| format!("    ip saddr {old} udp dport {port} ip saddr set {name}\n"));
        let goes = named().map(|(old, name)| format!("    ip daddr {name} udp sport {port} ip daddr set {old}\n"));
        let (comes, goes) = (comes.collect::<String>(), goes.collect::<String>());
        // It is made anew, whether it was there or not.
        return format!(
            "{table} {{}}\ndelete {table}\n{table} {{\n  chain comes {{\n    type filter hook prerouting priority -300;\n{comes}  }}\n  \
             chain goes {{\n    type filter hook postrouting priority 300;\n{goes}  }}\n  chain arrives {{\n    type filter hook prerouting priority -150;\n    \
             iifname \"{tunnel}\" ct mark set ct mark or {bit}\n    iifname != \"{tunnel}\" {answers}\n  }}\n  \
             chain answers {{\n    type route hook output priority -150;\n    {answers}\n  }}\n  \
             chain passes {{\n    type filter hook forward priority -150;\n    \
             oifname \"{tunnel}\" tcp flags syn tcp option maxseg size set rt mtu\n  }}\n}}\n"
        );
    }
    let answers = format!("-m conntrack --ctdir REPLY -m connmark --mark {MARK} -j MARK --or-mark {bit}");
    [
        format!("PREROUTING -i {tunnel} -j CONNMARK --or-mark {bit}"),
        format!("PREROUTING ! -i {tunnel} {answers}"),
        format!("OUTPUT {answers}"),
        format!("FORWARD -o {tunnel} -p tcp --tcp-flags SYN,RST SYN -j TCPMSS --clamp-mss-to-pmtu"),
    ]
    .iter()
    .map(|rule| format!("iptables -t mangle -C {rule} 2> /dev/null || iptables -t mangle -A {rule}\n"))
    .collect()
}

/// The chains by which a firewall made with `nft` looks at what comes to the server itself, as family, table and name.
/// Those that `iptables` made are its own, and are left out if it is there: it does not understand what others put in.
pub fn doors(rules: &str, iptables: bool) -> Vec<[String; 3]> {
    let (mut table, mut chain, mut found) = (None, None, Vec::new());
    for line in rules.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words[..] {
            ["table", family, name, "{"] => table = Some((family, name)),
            ["chain", name, "{"] => chain = Some(name),
            ["type", "filter", "hook", "input", ..] => {
                let (Some((family, table)), Some(chain)) = (table, chain) else { continue };
                let theirs = iptables && chain == "INPUT" && family == "ip";
                if ["ip", "inet"].contains(&family) && !theirs {
                    found.push([family, table, chain].map(str::to_owned));
                }
            }
            _ => {}
        }
    }
    found
}

/// How a server starts unless someone at its screen chooses otherwise.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Start {
    /// The version of the kernel, such as `6.1.0-28-amd64`.
    pub kernel: String,
    /// What the kernel is told.
    pub words: String,
}

/// Reads this from the boot menu that GRUB's own tools make. `running` is the version that the server runs now.
pub fn start(menu: &str, running: &str) -> Option<Start> {
    let entries = menu.lines().skip_while(|line| !line.trim_start().starts_with("menuentry"));
    let all: Vec<Start> = entries
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            words.next().filter(|word| ["linux", "linux16", "linuxefi"].contains(word))?;
            let kernel = words.next()?.rsplit('/').next()?.strip_prefix("vmlinuz-")?.to_owned();
            let mut words: Vec<&str> = words.filter(|word| !word.starts_with('$')).collect();
            // The disk may hold what a server wrote there when it was sent to sleep, and that is not to be woken.
            words.push("noresume");
            // The last one is where the system's own messages go, and there is no screen on Virtax.
            if !words.iter().any(|word| word.starts_with("console=ttyS0")) {
                words.push("console=ttyS0,115200");
            }
            Some(Start { kernel, words: words.join(" ") })
        })
        .collect();
    // The first entry, unless someone chose another. That can be written in many ways, and is most likely what runs.
    let chosen = menu.lines().filter_map(|line| line.trim().strip_prefix("set default=")).any(|entry| {
        let entry = entry.trim_matches('"');
        entry != "0" && entry != "${next_entry}"
    });
    all.iter().find(|start| !chosen || start.kernel == running).or(all.first()).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_go_back_by_the_way_that_the_question_came() {
        let old = ["203.0.113.10".parse().unwrap(), "203.0.113.11".parse().unwrap()];
        let nft = way_back("touchdown", 17462, &old, true);
        assert!(nft.contains("ip saddr 203.0.113.11 udp dport 17462 ip saddr set 192.0.0.9\n"), "{nft}");
        assert!(nft.contains("ip daddr 192.0.0.8 udp sport 17462 ip daddr set 203.0.113.10\n"), "{nft}");
        assert!(nft.contains("iifname \"touchdown\" ct mark set ct mark or 0x20000000\n"), "{nft}");
        assert_eq!(nft.matches("ct direction reply ct mark and 0x20000000 == 0x20000000").count(), 2);
        assert_eq!(nft.matches('{').count(), nft.matches('}').count());
        let iptables = way_back("touchdown", 17462, &old, false);
        assert_eq!(iptables.lines().count(), 4);
        assert!(iptables.lines().all(|line| line.matches("iptables -t mangle -").count() == 2), "{iptables}");
    }

    #[test]
    fn a_firewall_is_found_by_where_it_stands() {
        let rules = "table inet filter {\n\tset friends {\n\t\ttype ipv4_addr\n\t}\n\n\tchain input {\n\t\ttype filter hook \
             input priority filter; policy drop;\n\t\ttcp dport 22 accept\n\t}\n\n\tchain forward {\n\t\ttype filter hook forward \
             priority filter; policy accept;\n\t}\n}\ntable ip filter {\n\tchain INPUT {\n\t\ttype filter hook input priority \
             filter; policy drop;\n\t}\n}\ntable ip6 filter {\n\tchain INPUT {\n\t\ttype filter hook input priority filter; \
             policy drop;\n\t}\n}\n";
        let found = |iptables| doors(rules, iptables).iter().map(|door| door.join(" ")).collect::<Vec<_>>();
        assert_eq!(found(true), ["inet filter input"]);
        assert_eq!(found(false), ["inet filter input", "ip filter INPUT"]);
        assert!(doors("", false).is_empty());
    }

    fn placed(what: &str) -> Place {
        match what {
            "UUID=4f1c" | "UUID=F8D3-1A0C" | "PARTUUID=9e02-01" => Place::Here,
            "/dev/sda2" => Place::Renamed("UUID=77aa".into()),
            _ => Place::Gone,
        }
    }

    #[test]
    fn a_server_starts_without_the_disks_that_did_not_come_along() {
        let text = "# <file system> <mount point>\nUUID=4f1c  / ext4 rw,errors=remount-ro 0 1\n\
                    UUID=\"F8D3-1A0C\" /boot/efi vfat umask=0077 0 1\n/dev/sda2 /home ext4 defaults 0 2\n\
                    /dev/xvdf1\t/ext4 ext4 ext4 0 2\nUUID=dead /old ext4 defaults,nofail 0 2\nLABEL=x /y ext4 noauto 0 0\n\
                    /swapfile none swap sw 0 0\nnas:/export /nas nfs defaults 0 0\ntmpfs /tmp tmpfs defaults 0 0\nbroken";
        let (new, changes) = fstab(text, placed);
        let expected = text
            .replace("/dev/sda2 /home", "UUID=77aa /home")
            .replace("/ext4 ext4 ext4 0", "/ext4 ext4 ext4,nofail,x-systemd.device-timeout=1s 0");
        assert_eq!(new, expected);
        assert_eq!(changes.len(), 2, "{changes:?}");
        assert_eq!(fstab(&new, |what| if what == "UUID=77aa" { Place::Here } else { placed(what) }), (new, vec![]));
    }

    /// Reads netplan's settings of the card `name` out of what `netplan` answered.
    fn card(text: &str, name: &str) -> Yaml {
        YamlLoader::load_from_str(text).unwrap()[0]["network"]["ethernets"][name].clone()
    }

    #[test]
    fn netplan_asks_for_an_address() {
        // As cloud-init writes it, and as people do.
        let cloud = "network:\n    version: 2\n    ethernets:\n        eth0:\n            dhcp4: true\n            \
                     match:\n                macaddress: 52:54:00:12:34:56\n            set-name: ens3\n";
        let new = netplan(cloud, "ens3", "52:54:00:12:34:56").unwrap().unwrap();
        assert_eq!(card(&new, "eth0")["match"]["name"].as_str(), Some("ens3"));
        assert!(card(&new, "eth0")["match"]["macaddress"].is_badvalue(), "{new}");

        let fixed = "network:\n  version: 2\n  renderer: networkd\n  ethernets:\n    ens3:\n      addresses: [192.0.2.10/24]\n      \
                     mtu: 1400\n      routes:\n        - {to: default, via: 192.0.2.1}\n      nameservers:\n        \
                     addresses: [192.0.2.1]\n        search: [corp.example]\n    ens4:\n      addresses: [10.0.0.5/24]\n";
        let new = netplan(fixed, "ens3", "").unwrap().unwrap();
        let main = card(&new, "ens3");
        assert_eq!((main["dhcp4"].as_bool(), main["mtu"].as_i64()), (Some(true), Some(1400)));
        assert!(!new.contains("192.0.2"), "{new}");
        assert_eq!(main["nameservers"]["search"][0].as_str(), Some("corp.example"));
        assert_eq!(card(&new, "ens4")["optional"].as_bool(), Some(true));
        assert!(new.contains("renderer: networkd") && new.contains("10.0.0.5/24"), "{new}");
        assert_eq!(netplan(&new, "ens3", "").unwrap().unwrap(), new, "done twice it is another");

        let pattern = "network: {version: 2, ethernets: {any: {match: {name: \"en*\"}, dhcp4: true}}}";
        assert!(netplan(pattern, "ens3", "").unwrap().is_some());
        assert!(netplan(pattern, "eth0", "").unwrap().is_none());
        assert!(netplan("network: {version: 2}", "ens3", "").unwrap().is_none());
        assert!(netplan("", "ens3", "").unwrap().is_none());
        assert!(netplan("a: [", "ens3", "").is_err());
        // A server with two ways out: its second way is not here, and this one has to be the way out.
        let second = "network:\n  version: 2\n  ethernets:\n    ens3:\n      dhcp4: true\n      dhcp4-overrides: {use-routes: false}\n      \
                      routing-policy: [{from: 192.0.2.10, table: 7}]\n";
        let new = netplan(second, "ens3", "").unwrap().unwrap();
        assert!(!new.contains("use-routes") && !new.contains("table"), "{new}");
        let already = "network: {version: 2, ethernets: {ens3: {dhcp4: true}}} # mine\n";
        assert_eq!(netplan(already, "ens3", "").unwrap().as_deref(), Some(already));
    }

    #[test]
    fn ifup_asks_for_an_address() {
        let text = "source /etc/network/interfaces.d/*\nauto lo\niface lo inet loopback\n\n# the way out\nauto ens3\n\
                    iface ens3 inet static\n\taddress 192.0.2.10/24\n\tgateway 192.0.2.1\n\tdns-search corp.example\n\
                    \tpost-up /usr/local/bin/tell\n\tup ip route add default via 172.31.1.1 dev ens3\niface ens3 inet6 static\n    address 2001:db8::1/64\nauto ens3:1\n\
                    iface ens3:1 inet static\n    address 192.0.2.11/24\nauto ens4\niface ens4 inet static\n  address 10.0.0.5/24\n";
        let new = interfaces(text, "ens3").unwrap();
        let live: Vec<&str> =
            new.lines().filter(|line| !line.starts_with('#') && !line.is_empty()).map(str::trim).collect();
        let expected = "source /etc/network/interfaces.d/*|auto lo|iface lo inet loopback|auto ens3|iface ens3 inet dhcp|\
                        dns-search corp.example|post-up /usr/local/bin/tell|auto ens4|iface ens4 inet static|address 10.0.0.5/24";
        assert_eq!(live.join("|"), expected);
        assert!(new.contains("# touchdown: \taddress 192.0.2.10/24"), "{new}");
        assert_eq!(interfaces(&new, "ens3").unwrap(), new, "done twice it is another");
        assert!(interfaces(text, "eth0").is_none());
    }

    #[test]
    fn the_boot_menu_finds_the_root() {
        let text =
            "linux /boot/vmlinuz root=/dev/sda2 ro quiet\nlinux /boot/old root=/dev/sda2 ro\nlinux /x root=UUID=4f1c\n";
        let (new, changes) = menu(text, placed);
        assert_eq!(new, text.replace("/dev/sda2", "UUID=77aa"));
        assert_eq!(changes.len(), 1);
    }

    #[test]
    fn a_server_starts_the_kernel_that_its_menu_would() {
        let menu = |default: &str| {
            format!(
                "if [ \"${{next_entry}}\" ] ; then\n  set default=\"${{next_entry}}\"\nelse\n  set default=\"{default}\"\nfi\n\
                 menuentry 'Debian' {{\n\tlinux\t/boot/vmlinuz-6.1.0-28-amd64 root=UUID=x ro $vt_handoff quiet\n\
                 \tinitrd\t/boot/initrd.img-6.1.0-28-amd64\n}}\n\
                 menuentry 'older' {{\n\tlinux\t/vmlinuz-6.1.0-20-amd64 root=UUID=x ro console=ttyS0\n}}\n"
            )
        };
        let first = start(&menu("0"), "6.1.0-20-amd64").unwrap();
        assert_eq!(first.kernel, "6.1.0-28-amd64");
        assert_eq!(first.words, "root=UUID=x ro quiet noresume console=ttyS0,115200");
        for chosen in ["1>2", "${saved_entry}"] {
            let running = start(&menu(chosen), "6.1.0-20-amd64").unwrap();
            assert_eq!(
                (running.kernel.as_str(), running.words.as_str()),
                ("6.1.0-20-amd64", "root=UUID=x ro console=ttyS0 noresume")
            );
        }
        assert_eq!(start(&menu("2"), "gone").unwrap(), first);
        assert_eq!(start("set default=0\n", "6.1.0-20-amd64"), None);
    }

    #[test]
    fn an_address_is_found_whole() {
        let text = "listen 192.0.2.10:80;\nlisten 192.0.2.100;\n# 192.0.2.10\nat 1192.0.2.10\nIt is 192.0.2.10.\n192.0.2.10.5\n";
        assert_eq!(names(text, "192.0.2.10"), [1, 5]);
    }

    #[test]
    fn what_comes_to_the_new_address_reaches_the_old() {
        assert!(
            redirect("ens3", "192.0.2.10", &[80, 443], true)
                .unwrap()
                .contains("tcp dport { 80, 443 } dnat to 192.0.2.10")
        );
        assert_eq!(redirect("ens3", "192.0.2.10", &[80, 443], false).unwrap().lines().count(), 2);
        assert!(redirect("ens3", "192.0.2.10", &[], true).is_err());
    }
}

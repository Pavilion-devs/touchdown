//! The new server's end of the way by which people get here who still come to the old server's address.
//!
//! What the old server passes on comes out of the tunnel as it arrived there, with the address of who sent it. So the old
//! address is one of this server's own, and what answers from there has to go back through the tunnel, and not to the
//! network that this server is on now. If the old server's kernel kept track of its connections, those that came by the tunnel
//! are marked for that. The mark is on the connection and not only on what this server's own programs say, as a container may
//! be the one that answers. If it did not, it had no container that others reach, and all that this server says from the old
//! address goes back. This one is not to begin with such a list then: it has little room on a small server, and once it is
//! full the kernel drops who comes.
//!
//! This runs at each start, after the server's own firewall is up, as that may take all rules away when it starts.

use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use touchdown_fitter::settings;
use touchdown_wire::tunnel::{self, End, NAME, PORT};

/// The number of the routes that lead back, and of the rule that has them used.
const ROUTES: &str = "17462";
/// The place of the rule before that one.
const NEARBY: &str = "17461";
/// An address that is set apart for being nobody's (RFC 7600).
const NOBODY: &str = "192.0.0.8/32";
/// On all that the tunnel itself sends.
const OUTSIDE: u32 = 0x4000_0000;

/// Opens this end, as the file says.
pub fn open(path: &str) -> Result<Value> {
    let end: End = serde_json::from_slice(&fs::read(path).context(path.to_owned())?).context(path.to_owned())?;
    for address in &end.addresses {
        let there = run("ip", &["-o", "-4", "address", "show", "dev", &end.card], None).unwrap_or_default();
        ensure!(
            !there.contains(&format!(" {address}/")),
            "this server has got the old server's address {address} from its new network"
        );
        run("ip", &["address", "replace", &format!("{address}/32"), "dev", "lo"], None)?;
    }
    tunnel::listen(&end, PORT, OUTSIDE).context("this kernel's WireGuard")?;
    // People come from everywhere, and not only from where the routes would send them an answer by the tunnel. For that the
    // tunnel also has to have an address, whichever it is: Linux is stricter with a card that has none.
    run("ip", &["address", "replace", NOBODY, "dev", NAME, "scope", "link"], None)?;
    fs::write(format!("/proc/sys/net/ipv4/conf/{NAME}/rp_filter"), "2").context("rp_filter")?;
    run("ip", &["route", "replace", "default", "dev", NAME, "table", ROUTES, "protocol", "kernel"], None)?;
    let (nft, iptables) = (has("nft"), has("iptables"));
    let marks = end.tracks.is_some() && (nft || iptables);
    for one in &who_goes_back(&end, marks) {
        if !marks {
            // Who asks from a network of this server's own, such as a VPN that ends here, did not come by the tunnel.
            rule(NEARBY, one, &["lookup", "main", "suppress_prefixlength", "0"])?;
        }
        rule(ROUTES, one, &["lookup", ROUTES])?;
    }
    let mtu = fs::read_to_string(format!("/sys/class/net/{NAME}/mtu"))?.trim().parse()?;
    if nft {
        run("nft", &["-f", "-"], Some(&settings::way_back(mtu, true, marks)))?;
    } else if iptables {
        run("sh", &["-e"], Some(&settings::way_back(mtu, false, marks)))?;
    }
    if let Some(connections) = end.tracks.filter(|_| marks) {
        // Better a way in with little room than none.
        let _ = run("sh", &["-ec", &settings::room(connections)], None);
    }
    between_the_two(&end)?;
    tunnel::meet(&end, None)?;
    let let_in = let_in(nft, iptables)?;
    Ok(json!({"event": "tunnel", "let_in": let_in}))
}

/// Lets the tunnel's own packets go between the two servers. They come from the old one, whose address is one of this
/// server's own now, and Linux takes such packets for forged, and would send the answers to itself. So what the tunnel sends
/// does not look among this server's own addresses, for which that has to be a later place to look and no longer the first
/// (as the kernel's own guide does for VRF). Everything else from outside that claims to be the old server is still dropped.
fn between_the_two(end: &End) -> Result<()> {
    let (card, port) = (end.card.as_str(), PORT.to_string());
    rule("1", &["fwmark".into(), format!("{OUTSIDE:#x}/{OUTSIDE:#x}")], &["lookup", "main"])?;
    for address in &end.addresses {
        let from = ["iif".to_owned(), card.to_owned(), "from".to_owned(), address.to_string()];
        let tunnel = ["ipproto", "udp", "dport", &port].map(str::to_owned);
        rule("2", &[&from[..], &tunnel].concat(), &["lookup", "local"])?;
        rule("3", &from, &["blackhole"])?;
    }
    // Never without one that leads to its own addresses.
    let there = run("ip", &["rule"], None)?;
    if !there.lines().any(|line| line.split_whitespace().eq(["4:", "from", "all", "lookup", "local"])) {
        run("ip", &["rule", "add", "lookup", "local", "priority", "4", "protocol", "kernel"], None)?;
    }
    if there.lines().any(|line| line.starts_with("0:")) {
        run("ip", &["rule", "del", "priority", "0"], None)?;
    }
    for (what, value) in [("accept_local", "1"), ("rp_filter", "2")] {
        fs::write(format!("/proc/sys/net/ipv4/conf/{card}/{what}"), value).with_context(|| what.to_owned())?;
    }
    Ok(())
}

/// Says where some packets look up their way, or that they have none. The rule is said to be the kernel's own, as
/// systemd-networkd takes all others away that it did not make.
fn rule(place: &str, who: &[String], what: &[&str]) -> Result<()> {
    let who: Vec<&str> = who.iter().map(String::as_str).collect();
    let rule = [&who, what, &["priority", place, "protocol", "kernel"]].concat();
    // That of an earlier try, as the kernel takes the same one twice.
    while run("ip", &[&["rule", "del"], &rule[..]].concat(), None).is_ok() {}
    run("ip", &[&["rule", "add"], &rule[..]].concat(), None).map(drop)
}

/// By which rule answers go back: those of marked connections, or, where nothing marks them, all that this server says from
/// the old address. There is no container there either, nor a rule that leads from the new address to the old one.
fn who_goes_back(end: &End, marks: bool) -> Vec<Vec<String>> {
    if marks {
        return vec![vec!["fwmark".into(), settings::MARK.into()]];
    }
    end.addresses.iter().map(|address| vec!["from".into(), address.to_string()]).collect()
}

/// Has the server's firewall let the tunnel in, if it has one that keeps others out. Answers what was asked to.
fn let_in(nft: bool, iptables: bool) -> Result<Vec<String>> {
    let port = PORT.to_string();
    let mut asked = Vec::new();
    if iptables {
        let rules = run("iptables", &["-S", "INPUT"], None).unwrap_or_default();
        if rules.lines().any(|line| line != "-P INPUT ACCEPT") {
            let rule = ["INPUT", "-p", "udp", "--dport", &port, "-j", "ACCEPT"];
            run("iptables", &[&["-I"], &rule[..]].concat(), None)?;
            asked.push("iptables".to_owned());
        }
    }
    if nft {
        for [family, table, chain] in settings::doors(&run("nft", &["list", "ruleset"], None)?, iptables) {
            let rule = ["insert", "rule", &family, &table, &chain, "udp", "dport", &port, "accept"];
            run("nft", &rule, None)?;
            asked.push(format!("{family} {table} {chain}"));
        }
    }
    Ok(asked)
}

fn has(program: &str) -> bool {
    ["/usr/sbin", "/sbin", "/usr/bin", "/bin"].iter().any(|folder| fs::metadata(format!("{folder}/{program}")).is_ok())
}

fn run(program: &str, words: &[&str], input: Option<&str>) -> Result<String> {
    let mut command = Command::new(program);
    command.args(words).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().context(program.to_owned())?;
    if let (Some(mut to), Some(input)) = (child.stdin.take(), input) {
        to.write_all(input.as_bytes())?;
    }
    let ran = child.wait_with_output()?;
    if !ran.status.success() {
        bail!("`{program} {}`: {}", words.join(" "), String::from_utf8_lossy(&ran.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&ran.stdout).into_owned())
}
